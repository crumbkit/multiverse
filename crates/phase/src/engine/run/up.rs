//! `up`: starts the apps of a plan in their order.
//!
//! When a process fails to start, `up` stops what it started of that app,
//! starts no further app, and reports which apps started. When the caller
//! cancels, or any failure ends the operation, `up` stops everything it
//! started, and goes on stopping after a stop fails. Those stops each get
//! their process's grace and twice the kill wait from the moment they
//! start. `up` then removes the record's entries of apps that it never
//! tried to start, and removes the record when nothing in it may run.

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::run::oneshot::Rerun;
use crate::engine::run::order::Chosen;
use crate::engine::run::ports::listen;
use crate::engine::run::start_process::Step;
use crate::engine::run::{Op, StopsByApp};
use crate::env::AppliedEnvironment;
use crate::error::{NotRunnable, PhaseError};
use crate::name::{AppName, ProcessName};
use crate::plan::{AppPlan, Plan, RunnerKind};
use crate::record::run::{PlanHash, RunRecord};
use crate::report::{AppOutcome, AppReport, Note, Report};
use crate::source::Source;

/// How one app's start ended.
pub(super) enum AppStep {
    /// The app has this outcome.
    Done(AppOutcome, Vec<Note>),
    /// The caller cancelled the operation while the app started.
    Cancelled(Vec<Note>),
}

impl Op<'_, '_> {
    /// Carries out `up` for `chosen`, then removes the record's entries of
    /// the apps that it never tried to start, and the record itself when
    /// nothing in it is left running.
    pub(super) fn up(&mut self, plan: &Plan, chosen: &[Chosen<'_>]) -> Result<Report, PhaseError> {
        let mut attempted = BTreeSet::new();
        let report = self.start_all(plan, chosen, &mut attempted)?;
        let unattempted: Vec<AppName> = chosen
            .iter()
            .map(|choice| choice.app.name.clone())
            .filter(|name| !attempted.contains(name))
            .collect();
        self.journal.forget_unstarted(&unattempted)?;
        self.journal.finish_keeping_exits()?;
        Ok(report)
    }

    /// Starts the apps of `chosen` in order, adding each app that it tries
    /// to start to `attempted`.
    fn start_all(
        &mut self,
        plan: &Plan,
        chosen: &[Chosen<'_>],
        attempted: &mut BTreeSet<AppName>,
    ) -> Result<Report, PhaseError> {
        let mut refused = BTreeMap::new();
        let mut planned = RunRecord::new(self.workspace.clone(), PlanHash::new(plan.digest()));
        for choice in chosen {
            match self.plan_app(planned.clone(), choice) {
                Ok(record) => planned = record,
                Err(error) => {
                    refused.insert(choice.app.name.clone(), error);
                }
            }
        }
        self.journal.plan(planned)?;
        let mut reports: Vec<AppReport> = Vec::new();
        let mut unready: BTreeSet<AppName> = BTreeSet::new();
        let mut halted = false;
        for (at, choice) in chosen.iter().enumerate() {
            let name = &choice.app.name;
            if let Some(error) = refused.remove(name) {
                unready.insert(name.clone());
                reports.push(AppReport::new(name.clone(), AppOutcome::errored(&error)));
                continue;
            }
            if halted
                || choice
                    .app
                    .depends
                    .iter()
                    .any(|depend| unready.contains(depend))
            {
                unready.insert(name.clone());
                reports.push(AppReport::new(name.clone(), AppOutcome::NotStarted));
                continue;
            }
            let rest = chosen.get(at..).unwrap_or_default();
            if self.cancel.is_cancelled() {
                return self.cancelled(reports, Vec::new(), rest);
            }
            attempted.insert(name.clone());
            let step = match self.start_app(choice, None, Rerun::Up) {
                Ok(step) => step,
                Err(error) => return Err(self.abort(error)),
            };
            match step {
                AppStep::Done(outcome, notes) => {
                    if !matches!(
                        outcome,
                        AppOutcome::Started | AppOutcome::Restarted | AppOutcome::AlreadyRunning
                    ) {
                        unready.insert(name.clone());
                        halted = true;
                    }
                    reports.push(AppReport::new(name.clone(), outcome).with_notes(notes));
                }
                AppStep::Cancelled(notes) => return self.cancelled(reports, notes, rest),
            }
        }
        Ok(Report::new(reports))
    }

    /// Returns `planned` with the objects that starting `choice` creates,
    /// or the failure that keeps phase from running it.
    fn plan_app(&self, planned: RunRecord, choice: &Chosen<'_>) -> Result<RunRecord, PhaseError> {
        let app = choice.app;
        let mut planned = planned.app(&app.name, &app.depends);
        match app.runner {
            RunnerKind::Host => {
                runnable(app)?;
                for process in &choice.processes {
                    planned = planned.planned_host_process(
                        &app.name,
                        &process.name,
                        Some(process.stop),
                        listen(app, process),
                    );
                }
            }
            RunnerKind::Container => {
                let objects = self.engine.containers.objects(&self.workspace, app)?;
                for (process, name) in objects.containers {
                    planned = planned.container(&app.name, &process, name);
                }
                for name in objects.networks {
                    planned = planned.network(name);
                }
                for (name, lifetime) in objects.volumes {
                    planned = planned.volume(name, lifetime);
                }
            }
        }
        Ok(planned)
    }

    /// Starts the processes of `choice`, each with the environment that
    /// `fresh` holds for it, or resolving it when `fresh` holds none. A
    /// completed oneshot is left alone when `rerun` allows it, as the
    /// `oneshot` module says.
    ///
    /// # Errors
    ///
    /// Returns the failures that end the whole operation:
    /// [`PhaseError::Environment`] and the errors of writing the record.
    pub(super) fn start_app(
        &mut self,
        choice: &Chosen<'_>,
        mut fresh: Option<&mut BTreeMap<ProcessName, Box<dyn AppliedEnvironment>>>,
        rerun: Rerun,
    ) -> Result<AppStep, PhaseError> {
        let app = choice.app;
        if app.runner == RunnerKind::Container {
            return self.start_containers(choice);
        }
        let mark = self.started.len();
        let mut notes = Vec::new();
        let mut any = false;
        let mut restarted = false;
        for process in &choice.processes {
            if self.leaves_oneshot(app, process, rerun) {
                continue;
            }
            let environment = fresh
                .as_deref_mut()
                .and_then(|fresh| fresh.remove(&process.name));
            let step = self.start_process(app, process, environment, &mut notes)?;
            let outcome = match step {
                Step::Ready | Step::Completed => {
                    any = true;
                    continue;
                }
                Step::Restarted => {
                    restarted = true;
                    continue;
                }
                Step::AlreadyRunning => continue,
                Step::Cancelled => return Ok(AppStep::Cancelled(notes)),
                Step::Uncertain => return Ok(AppStep::Done(AppOutcome::StartUncertain, notes)),
                Step::Left => AppOutcome::Left,
                Step::Failed(problem) => AppOutcome::failed(process.name.clone(), problem),
                Step::Unready(problem) => AppOutcome::failed_earlier(process.name.clone(), problem),
                Step::Errored(error) => AppOutcome::errored(&error),
            };
            self.stop_since(mark, &mut StopsByApp::new(), &mut notes)?;
            return Ok(AppStep::Done(outcome, notes));
        }
        // An app that restarted a process is reported as restarted even if
        // it also started another from nothing, so a host program that rolls
        // back whole apps leaves the restarted process running.
        let outcome = if restarted {
            AppOutcome::Restarted
        } else if any {
            AppOutcome::Started
        } else {
            AppOutcome::AlreadyRunning
        };
        Ok(AppStep::Done(outcome, notes))
    }

    /// Stops everything this operation started, and returns the report of
    /// a cancelled operation. The apps it reported started are stopped,
    /// the app it was starting, the first of `rest`, is stopped with the
    /// `notes` it collected, and the rest did not start. Each report keeps
    /// the notes its app collected while it started.
    ///
    /// # Errors
    ///
    /// Returns the first failure of the stops, once every stop is tried.
    fn cancelled(
        &mut self,
        reports: Vec<AppReport>,
        notes: Vec<Note>,
        rest: &[Chosen<'_>],
    ) -> Result<Report, PhaseError> {
        let mut by_app = StopsByApp::new();
        self.stop_since(0, &mut by_app, &mut Vec::new())?;
        let stopped = |by_app: &mut StopsByApp, app: &AppName, mut kept: Vec<Note>| {
            by_app.remove(app).map(|(found, all)| {
                kept.extend(found);
                let outcome = if all {
                    AppOutcome::Stopped
                } else {
                    AppOutcome::Left
                };
                AppReport::new(app.clone(), outcome).with_notes(kept)
            })
        };
        let mut apps: Vec<AppReport> = reports
            .into_iter()
            .map(|report| match report.outcome {
                AppOutcome::Started | AppOutcome::Restarted => {
                    stopped(&mut by_app, &report.app, report.notes.clone()).unwrap_or(report)
                }
                AppOutcome::AlreadyRunning
                | AppOutcome::NotStarted
                | AppOutcome::Failed { .. }
                | AppOutcome::Stopped
                | AppOutcome::Untouched
                | AppOutcome::NotRunning
                | AppOutcome::KeptRunning { .. }
                | AppOutcome::StartUncertain
                | AppOutcome::StopUncertain
                | AppOutcome::Left
                | AppOutcome::Errored { .. } => report,
            })
            .collect();
        let mut current = Some(notes);
        for choice in rest {
            let name = choice.app.name.clone();
            let kept = current.take().unwrap_or_default();
            let report = stopped(&mut by_app, &name, kept.clone())
                .unwrap_or_else(|| AppReport::new(name, AppOutcome::NotStarted).with_notes(kept));
            apps.push(report);
        }
        Ok(Report::new(apps))
    }
}

/// Returns why phase cannot run the host processes of `app` yet, if it
/// cannot. A release and a checkout with a build need their program
/// settled first, which a later release does.
fn runnable(app: &AppPlan) -> Result<(), PhaseError> {
    let refuse = |reason| {
        Err(PhaseError::NotRunnable {
            app: app.name.clone(),
            reason,
        })
    };
    match &app.source {
        Source::Release { .. } => refuse(NotRunnable::Release),
        Source::Checkout { build: Some(_), .. } => refuse(NotRunnable::CheckoutBuild),
        Source::Checkout { build: None, .. } | Source::Image { .. } => Ok(()),
    }
}
