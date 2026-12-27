//! `restart`: stops the named apps and starts them again.
//!
//! `restart` stops each running process with the caller's deadline and
//! starts it again. When the caller cancels, `restart` stops what it
//! started of the app it was restarting, leaves the apps it already
//! restarted running, and reports the apps it had not reached as
//! untouched.

use std::collections::{BTreeMap, BTreeSet};

use crate::clock::now;
use crate::engine::run::oneshot::{Rerun, completed_targets};
use crate::engine::run::order::Chosen;
use crate::engine::run::stop::{self, Stopped, Target};
use crate::engine::run::up::AppStep;
use crate::engine::run::{Op, StopsByApp};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::RunnerKind;
use crate::report::{AppOutcome, AppReport, Note, Report};

impl Op<'_, '_> {
    /// Carries out `restart` for `chosen`.
    pub(super) fn restart(&mut self, chosen: &[Chosen<'_>]) -> Result<Report, PhaseError> {
        let mut running: Vec<(&Chosen<'_>, Vec<Target>)> = Vec::new();
        let mut reports = Vec::new();
        for choice in chosen {
            let mut targets = stop::running_targets(
                self.engine,
                self.journal.record(),
                &choice.app.name,
                &choice.processes,
            )?;
            // A completed oneshot runs again in its place among the
            // processes that `restart` starts again.
            targets.extend(completed_targets(
                self.journal.record(),
                &choice.app.name,
                &choice.processes,
            ));
            targets.sort_by_key(|target| {
                choice
                    .processes
                    .iter()
                    .position(|process| process.name == target.process)
            });
            if targets.is_empty() && choice.app.runner == RunnerKind::Host {
                reports.push(AppReport::new(
                    choice.app.name.clone(),
                    AppOutcome::NotRunning,
                ));
            } else {
                running.push((choice, targets));
            }
        }
        let mut fresh: BTreeMap<AppName, BTreeMap<ProcessName, Box<dyn AppliedEnvironment>>> =
            BTreeMap::new();
        for (choice, targets) in &running {
            for target in targets {
                let Some(process) = choice
                    .app
                    .processes
                    .iter()
                    .find(|process| process.name == target.process)
                else {
                    continue;
                };
                let environment = crate::env::resolve_required(
                    self.env,
                    &target.app,
                    process,
                    self.deadlines.ready,
                )
                .map_err(|source| PhaseError::Environment {
                    app: choice.app.name.clone(),
                    source,
                })?;
                // The start digests the compared values again. A digest that
                // fails here stops nothing.
                self.launch_values(choice.app, process)?;
                fresh
                    .entry(target.app.clone())
                    .or_default()
                    .insert(target.process.clone(), environment);
            }
        }
        for (choice, targets) in &running {
            if self.cancel.is_cancelled() {
                reports.push(AppReport::new(
                    choice.app.name.clone(),
                    AppOutcome::Untouched,
                ));
                continue;
            }
            let report = match self.restart_app(choice, targets, fresh.remove(&choice.app.name)) {
                Ok(report) => report,
                Err(error) => return Err(self.abort(error)),
            };
            // A restarted app ran before this operation, so a later failure
            // leaves it running.
            if report.outcome == AppOutcome::Restarted {
                self.started.clear();
            }
            reports.push(report);
        }
        Ok(Report::new(reports))
    }

    /// Returns the outcome of a restart's stop that left something behind:
    /// uncertain when the caller's deadline has passed, and left otherwise.
    fn left_by_stop(&self) -> AppOutcome {
        if now() >= self.deadlines.ready {
            AppOutcome::StopUncertain
        } else {
            AppOutcome::Left
        }
    }

    /// Stops the running `targets` of `choice` and starts them again with
    /// the environments of `fresh`. The stops give up at the caller's
    /// deadline. When the caller cancels while the app starts, the restart
    /// stops what it started of this app and leaves the apps it already
    /// restarted running.
    fn restart_app(
        &mut self,
        choice: &Chosen<'_>,
        targets: &[Target],
        fresh: Option<BTreeMap<ProcessName, Box<dyn AppliedEnvironment>>>,
    ) -> Result<AppReport, PhaseError> {
        let name = choice.app.name.clone();
        let mut notes = Vec::new();
        if choice.app.runner == RunnerKind::Container {
            return self.restart_containers(choice);
        }
        let deadline = self.deadlines.ready;
        for target in targets.iter().rev() {
            if target.keeper.is_none() && target.host.is_none() {
                continue;
            }
            let stopped =
                stop::stop_target(self.engine, &mut self.journal, target, deadline, &mut notes)?;
            if stopped != Stopped::Stopped {
                return Ok(AppReport::new(name, self.left_by_stop()).with_notes(notes));
            }
        }
        let only: BTreeSet<&ProcessName> = targets.iter().map(|target| &target.process).collect();
        let again = Chosen {
            app: choice.app,
            processes: choice
                .processes
                .iter()
                .copied()
                .filter(|process| only.contains(&process.name))
                .collect(),
        };
        let mut fresh = fresh.unwrap_or_default();
        let mark = self.started.len();
        let step = self.start_app(&again, Some(&mut fresh), Rerun::Always)?;
        Ok(match step {
            AppStep::Done(
                AppOutcome::Started | AppOutcome::Restarted | AppOutcome::AlreadyRunning,
                more,
            ) => {
                notes.extend(more);
                AppReport::new(name, AppOutcome::Restarted).with_notes(notes)
            }
            AppStep::Done(outcome, more) => {
                notes.extend(more);
                AppReport::new(name, outcome).with_notes(notes)
            }
            AppStep::Cancelled(more) => {
                notes.extend(more);
                self.cancelled_restart(name, mark, notes)?
            }
        })
    }

    /// Stops what a cancelled restart started of `app` since `mark`, and
    /// reports the app with `notes`.
    fn cancelled_restart(
        &mut self,
        app: AppName,
        mark: usize,
        mut notes: Vec<Note>,
    ) -> Result<AppReport, PhaseError> {
        let all = self.stop_since(mark, &mut StopsByApp::new(), &mut notes)?;
        let outcome = if all {
            AppOutcome::Stopped
        } else {
            AppOutcome::Left
        };
        Ok(AppReport::new(app, outcome).with_notes(notes))
    }

    /// Stops the recorded containers of the container app `choice` and
    /// starts them again through the container runner.
    fn restart_containers(&mut self, choice: &Chosen<'_>) -> Result<AppReport, PhaseError> {
        let name = choice.app.name.clone();
        let only: BTreeSet<&ProcessName> = choice
            .processes
            .iter()
            .map(|process| &process.name)
            .collect();
        let containers = self.recorded_containers(&name, Some(&only));
        if containers.is_empty() {
            return Ok(AppReport::new(name, AppOutcome::NotRunning));
        }
        let deadline = self.deadlines.ready;
        match stop::stop_containers(self.engine, &mut self.journal, &name, &containers, deadline) {
            Ok(true) => {}
            Ok(false) => return Ok(AppReport::new(name, self.left_by_stop())),
            Err(error) => return Ok(AppReport::new(name, AppOutcome::errored(&error))),
        }
        let mark = self.started.len();
        Ok(match self.start_containers(choice)? {
            AppStep::Done(AppOutcome::Started | AppOutcome::Restarted, notes) => {
                AppReport::new(name, AppOutcome::Restarted).with_notes(notes)
            }
            AppStep::Done(outcome, notes) => AppReport::new(name, outcome).with_notes(notes),
            AppStep::Cancelled(notes) => self.cancelled_restart(name, mark, notes)?,
        })
    }
}
