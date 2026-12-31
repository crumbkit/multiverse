//! `up`: starts each app of a plan once the apps that it depends on are
//! ready.
//!
//! Apps that do not depend on each other start together. One thread starts
//! the next app that can start, in the plan's order, then looks once at each
//! app that is not ready yet, and repeats. The launch of a container takes
//! longer than that of a process, because the thread waits until Docker has
//! started it, so `up` first starts the host apps that can start.
//!
//! When a process fails to start, `up` stops what it started of that app,
//! starts no further app, waits for none, and reports which apps started. An
//! app that was not ready by then keeps running, and the report names it as
//! started or restarted. The record says of a container left waiting that
//! nobody saw the end of its wait, so the next `up` replaces it.
//!
//! When the caller cancels, `up` stops everything it started. When an error
//! ends the operation, `up` stops what it started and leaves an app that
//! replaced a running one. It goes on stopping after a stop fails. Those
//! stops each get their process's grace and twice the kill wait from the
//! moment they start. `up` then removes the record's entries of apps that it
//! never tried to start, and removes the record when nothing in it may run.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::run::app_start::AppStart;
use crate::engine::run::order::Chosen;
use crate::engine::run::ports::listen;
use crate::engine::run::starting::AppStep;
use crate::engine::run::{Op, StopsByApp};
use crate::engine::wait_notice::Notices;
use crate::error::{NotRunnable, PhaseError};
use crate::name::AppName;
use crate::plan::{AppPlan, Plan, RunnerKind};
use crate::record::run::{PlanHash, RunRecord};
use crate::report::{AppOutcome, AppReport, Note, Report};
use crate::source::Source;

/// Where `up` is with one app.
enum Stage<'p> {
    /// `up` has not started the app.
    Waits,
    /// The app is starting, and is not ready yet.
    Starting(AppStart<'p>),
    /// The caller cancelled the operation while the app started, which gave
    /// these notes.
    Cancelled(Vec<Note>),
    /// The app's start ended with this report.
    Done(Box<AppReport>),
}

/// One app of an `up`.
struct Progress<'c, 'p> {
    /// The app and its processes that `up` starts.
    choice: &'c Chosen<'p>,
    /// Where `up` is with it.
    stage: Stage<'p>,
}

impl Progress<'_, '_> {
    /// Reports whether the app is ready, so the apps that depend on it can
    /// start.
    fn is_ready(&self) -> bool {
        matches!(&self.stage, Stage::Done(report) if ran(&report.outcome))
    }
}

/// What one turn of an app's start did.
enum Turn {
    /// The app is not ready yet.
    Unready,
    /// The app is ready.
    Ready,
    /// The app failed to start.
    Failed,
    /// The caller cancelled the operation.
    Cancelled,
}

/// Reports whether an app with `outcome` runs, as `up` wanted.
const fn ran(outcome: &AppOutcome) -> bool {
    matches!(
        outcome,
        AppOutcome::Started | AppOutcome::Restarted | AppOutcome::AlreadyRunning
    )
}

/// Returns the position of the next app of `apps` that can start: the first
/// host app whose dependencies are ready, or else the first such container
/// app. Each app comes after its dependencies in `apps`.
fn startable(apps: &[Progress<'_, '_>]) -> Option<usize> {
    let can_start = |at: usize, app: &Progress<'_, '_>| {
        matches!(app.stage, Stage::Waits)
            && apps
                .iter()
                .take(at)
                .filter(|other| app.choice.app.depends.contains(&other.choice.app.name))
                .all(Progress::is_ready)
    };
    let next = |runner| {
        apps.iter()
            .enumerate()
            .position(|(at, app)| app.choice.app.runner == runner && can_start(at, app))
    };
    next(RunnerKind::Host).or_else(|| next(RunnerKind::Container))
}

impl<'e> Op<'e, '_> {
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

    /// Starts the apps of `chosen` as the module docs say, adding each app
    /// that it tries to start to `attempted`.
    fn start_all(
        &mut self,
        plan: &Plan,
        chosen: &[Chosen<'_>],
        attempted: &mut BTreeSet<AppName>,
    ) -> Result<Report, PhaseError> {
        let mut planned = RunRecord::new(self.workspace.clone(), PlanHash::new(plan.digest()));
        let mut apps = Vec::new();
        for choice in chosen {
            let stage = match self.plan_app(planned.clone(), choice) {
                Ok(record) => {
                    planned = record;
                    Stage::Waits
                }
                Err(error) => Stage::Done(Box::new(AppReport::new(
                    choice.app.name.clone(),
                    AppOutcome::errored(&error),
                ))),
            };
            apps.push(Progress { choice, stage });
        }
        self.journal.plan(planned)?;
        loop {
            let next = startable(&apps);
            let mut turns: Vec<usize> = next.into_iter().collect();
            turns.extend(
                apps.iter()
                    .enumerate()
                    .filter(|(_, app)| matches!(app.stage, Stage::Starting(_)))
                    .map(|(at, _)| at),
            );
            if turns.is_empty() {
                break;
            }
            if self.cancel.is_cancelled() {
                return self.cancelled(apps);
            }
            if let Some(app) = next.and_then(|at| apps.get(at)) {
                attempted.insert(app.choice.app.name.clone());
            }
            let mut moved = next.is_some();
            for at in turns {
                match self.turn(&mut apps, at)? {
                    Turn::Unready => {}
                    Turn::Ready => moved = true,
                    Turn::Failed => return Ok(report(apps)),
                    Turn::Cancelled => return self.cancelled(apps),
                }
            }
            if !moved {
                pause(POLL_INTERVAL);
            }
        }
        Ok(report(apps))
    }

    /// Starts the app at position `at` of `apps`, or goes on with its start,
    /// and leaves the time that a launch or the host program's notice took
    /// out of the ready timeouts of the other apps.
    ///
    /// # Errors
    ///
    /// Returns the failures that end the whole operation, after stopping
    /// what it started. An app that replaced a running one and is not ready
    /// yet keeps running, unless its own start failed.
    fn turn<'p>(&mut self, apps: &mut [Progress<'_, 'p>], at: usize) -> Result<Turn, PhaseError>
    where
        'e: 'p,
    {
        let Some(Progress { choice, stage }) = apps.get_mut(at) else {
            return Ok(Turn::Unready);
        };
        let before = now();
        let notices = self.engine.settings.wait_notice;
        let told_before = notices.map_or(Duration::ZERO, Notices::took);
        let mut only_looked = false;
        let step = match stage {
            Stage::Waits => {
                let mut starting = AppStart::new(choice);
                let step = self.advance_app(&mut starting);
                *stage = Stage::Starting(starting);
                step
            }
            Stage::Starting(starting) => {
                let unreached = starting.unreached();
                let step = self.advance_app(starting);
                only_looked = starting.unreached() == unreached;
                step
            }
            Stage::Cancelled(_) | Stage::Done(_) => return Ok(Turn::Unready),
        };
        // Once each process of the app runs from this plan, the app uses only
        // what this plan says it depends on.
        let replaced = match (&step, &*stage) {
            (Ok(None), Stage::Starting(starting)) => !only_looked && starting.unreached() == 0,
            (Ok(Some(AppStep::Done(outcome, _))), _) => ran(outcome),
            _ => false,
        };
        let step = step.and_then(|step| {
            if replaced {
                let reached: Vec<_> = choice.processes.iter().map(|each| &each.name).collect();
                let app = choice.app;
                self.journal
                    .replace_depends(&app.name, &app.depends, &reached)?;
            }
            Ok(step)
        });
        let turn = match step {
            Ok(None) => Turn::Unready,
            Ok(Some(AppStep::Done(outcome, notes))) => {
                let turn = if ran(&outcome) {
                    Turn::Ready
                } else {
                    Turn::Failed
                };
                let log_start = self.log_start(&choice.app.name, &outcome);
                let mut report = AppReport::new(choice.app.name.clone(), outcome);
                report.notes = notes;
                report.log_start = log_start;
                *stage = Stage::Done(Box::new(report));
                turn
            }
            Ok(Some(AppStep::Cancelled(notes))) => {
                *stage = Stage::Cancelled(notes);
                Turn::Cancelled
            }
            Err(error) => {
                for app in &*apps {
                    if let Stage::Starting(starting) = &app.stage {
                        self.leave_replacement(starting);
                    }
                }
                return Err(self.abort(error));
            }
        };
        let took = if only_looked {
            let told = notices.map_or(Duration::ZERO, Notices::took);
            told.saturating_sub(told_before)
        } else {
            now() - before
        };
        if !took.is_zero() {
            for (other, app) in apps.iter_mut().enumerate() {
                if let Stage::Starting(starting) = &mut app.stage
                    && other != at
                {
                    starting.put_off(took);
                }
            }
        }
        Ok(turn)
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

    /// Stops everything this operation started, as [`Op::stop_since`] says,
    /// and returns the report of a cancelled operation in the order of `apps`.
    /// The apps that were started or starting are reported as stopped, and
    /// the apps that `up` did not reach did not start. Each report keeps the
    /// notes its app collected while it started.
    ///
    /// # Errors
    ///
    /// Returns the first failure of the stops, once every stop is tried.
    fn cancelled(&mut self, apps: Vec<Progress<'_, '_>>) -> Result<Report, PhaseError> {
        let mut by_app = StopsByApp::new();
        self.stop_since(0, &mut by_app, &mut Vec::new())?;
        let reports = apps
            .into_iter()
            .map(|app| {
                let name = app.choice.app.name.clone();
                let report = match app.stage {
                    Stage::Done(report) => *report,
                    Stage::Waits => AppReport::new(name, AppOutcome::NotStarted),
                    Stage::Starting(starting) => AppReport::new(name, AppOutcome::NotStarted)
                        .with_notes(starting.into_notes()),
                    Stage::Cancelled(notes) => {
                        AppReport::new(name, AppOutcome::NotStarted).with_notes(notes)
                    }
                };
                // An app that failed was stopped then, and one that replaced
                // a running app and became ready keeps running.
                let Some((found, all)) = by_app.remove(&report.app) else {
                    return report;
                };
                let mut notes = report.notes;
                notes.extend(found);
                let outcome = if all {
                    AppOutcome::Stopped
                } else {
                    AppOutcome::Left
                };
                AppReport::new(report.app, outcome).with_notes(notes)
            })
            .collect();
        Ok(Report::new(reports))
    }
}

/// Returns the report of an `up` that ended with `apps`, in their order. An
/// app whose start did not end keeps running.
fn report(apps: Vec<Progress<'_, '_>>) -> Report {
    let reports = apps
        .into_iter()
        .map(|app| {
            let name = app.choice.app.name.clone();
            let (outcome, notes) = match app.stage {
                Stage::Done(report) => return *report,
                Stage::Waits => (AppOutcome::NotStarted, Vec::new()),
                Stage::Starting(starting) => starting.left_waiting(),
                Stage::Cancelled(notes) => (AppOutcome::NotStarted, notes),
            };
            AppReport::new(name, outcome).with_notes(notes)
        })
        .collect();
    Report::new(reports)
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
