//! Says why a unit of an `up` did not start: the first app of phase's
//! report that failed, and each unit that waits for one whose secret has no
//! value. `start_problem` words the failure of a unit that phase started.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use phase::{AppName, AppOutcome, AppReport, Report, StatusRow, WorkspaceId};

use super::rollback::started_from_nothing;
use super::start_problem::Failed;
use super::{errored, left};
use crate::error::Error;
use crate::manifest::{Manifest, Unit};
use crate::phase_plan::MAIN;
use crate::phase_plan::secrets::WithSecrets;
use crate::record::Workspace;
use crate::runs::up_outcome::QUOTED_LINES;
use crate::runs::{FailedStart, ProcessNote, ProcessStatus, Runs, UpOutcome};
use crate::service::PROVISION_APP;

impl Runs {
    /// Returns the status of each unit of `order` that `blocked` names,
    /// from `rows`, with a note that names the withheld unit it needs.
    pub(super) fn blocked_statuses(
        workspace: &Workspace,
        manifest: &Manifest,
        order: &[AppName],
        blocked: &BTreeMap<AppName, AppName>,
        rows: &BTreeMap<String, StatusRow>,
    ) -> Vec<ProcessStatus> {
        order
            .iter()
            .filter_map(|name| {
                let needs = blocked.get(name)?;
                let name = name.as_str();
                let row = rows.get(name);
                let mut status = Self::phase_unit_status(workspace, Some(manifest), name, row);
                // A unit that already ran is left as it was, and keeps
                // running.
                let message = if row.is_some_and(|row| row.state.may_run()) {
                    format!(
                        "kept running as it was, because it depends on {needs}, which lacks a secret"
                    )
                } else {
                    format!(
                        "did not start, because it depends on {needs}, which did not start for want of a secret"
                    )
                };
                status.notes.push(ProcessNote::NotStarted {
                    needs: needs.to_string(),
                    message,
                });
                Some(status)
            })
            .collect()
    }

    /// Returns the outcome of the first app of `report` that failed to
    /// start, or `None` when every app started or already ran.
    pub(super) fn failure(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        report: &Report,
    ) -> Result<Option<UpOutcome>, Error> {
        if let Some(app) = failed_app(report) {
            let unit = app.app.as_str();
            match &app.outcome {
                AppOutcome::Failed {
                    problem,
                    started_by,
                    ..
                } => {
                    let log = self.phase_log(id, manifest, unit);
                    let needed_by = if started_by.is_this_operation() {
                        Vec::new()
                    } else {
                        self.dependants(workspace, manifest, id, unit)
                    };
                    let failed = Failed {
                        unit,
                        problem,
                        started_by: *started_by,
                        log,
                        needed_by,
                    };
                    return Ok(Some(self.start_problem(workspace, manifest, failed)?));
                }
                AppOutcome::Errored {
                    code,
                    message,
                    cause,
                    context,
                    ..
                } => {
                    return Err(if code == "phase::process::unstartable" {
                        Error::ProcessUnstartable {
                            process: unit.to_owned(),
                            source: io::Error::other(message.clone()),
                        }
                    } else {
                        errored(unit, code, message, *cause, context.as_ref())
                    });
                }
                AppOutcome::StartUncertain => {
                    return Err(Error::Phase {
                        code: "phase::start::uncertain",
                        message: format!(
                            "the deadline of up passed while phase was starting {unit}, so phase does not know whether it runs"
                        ),
                    });
                }
                AppOutcome::Left => {
                    let rows = self.phase_rows(workspace, Some(manifest))?;
                    return Ok(Some(UpOutcome::Left {
                        unstoppable: left(unit, app, rows.get(unit)),
                        not_started: not_started(report).collect(),
                    }));
                }
                AppOutcome::Started
                | AppOutcome::AlreadyRunning
                | AppOutcome::Restarted
                | AppOutcome::NotStarted
                | AppOutcome::Stopped
                | AppOutcome::Untouched
                | AppOutcome::NotRunning
                | AppOutcome::KeptRunning { .. }
                | AppOutcome::StopUncertain => {}
                _ => {}
            }
        }
        Ok(None)
    }

    /// Returns what the start of the first app of `report` that failed leaves
    /// to say, or `None` when none failed. `order` holds the units of
    /// `manifest` that `up` was to start, and `environment` the secret values
    /// that the lines of the app's log hide. The caller calls it before it
    /// stops what `up` started, while phase still says which oneshot runs.
    pub(super) fn failed_start(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        order: &[AppName],
        report: &Report,
        environment: &WithSecrets<'_>,
    ) -> Option<FailedStart> {
        let failed = failed_app(report)?;
        let unit = &failed.app;
        let ran = |name: &AppName| {
            report
                .apps
                .iter()
                .any(|app| app.app == *name && has_started(&app.outcome))
        };
        let rows = self
            .phase_rows(workspace, Some(manifest))
            .unwrap_or_default();
        let may_run = |name: &str| rows.get(name).is_none_or(|row| row.state.may_run());
        Some(FailedStart {
            unit: unit.to_string(),
            last_lines: self.last_lines(id, failed, environment),
            not_started: order
                .iter()
                .filter(|name| *name != unit && !ran(name))
                .map(ToString::to_string)
                .collect(),
            stopped: started_from_nothing(report)
                .into_iter()
                .map(|target| target.app.to_string())
                .filter(|name| match manifest.unit(name) {
                    // Nothing stops a oneshot that ran to its end.
                    Some(Unit::Process(process)) => !process.oneshot || may_run(name),
                    Some(Unit::Container(_)) => true,
                    None => false,
                })
                .collect(),
        })
    }

    /// Returns the last [`QUOTED_LINES`] lines, but for blank ones, that the
    /// host process of the app `failed` wrote in the start that failed, with each
    /// secret that `environment` knows hidden. It returns none when they cannot
    /// be read, and when this operation did not start the process: `up` may not
    /// know the secrets of a unit that an earlier operation started.
    fn last_lines(
        &self,
        id: &WorkspaceId,
        failed: &AppReport,
        environment: &WithSecrets<'_>,
    ) -> Vec<String> {
        self.phase
            .log_of_failed_start(id, failed)
            .map(|written| last_of(&environment.masks().hide(&written)))
            .unwrap_or_default()
    }

    /// Returns the log file that phase's keeper gives the host process
    /// `unit`, which is a process of `manifest` or one of mxv's own host
    /// apps, such as [`PROVISION_APP`] or `mxv-aws`, when the manifest
    /// declares services that need it, or `None` for a container, whose
    /// log comes from `docker logs`.
    fn phase_log(&self, id: &WorkspaceId, manifest: &Manifest, unit: &str) -> Option<PathBuf> {
        let own = (unit == PROVISION_APP && !manifest.services.is_empty())
            || manifest
                .backends()
                .iter()
                .any(|backend| backend.app() == unit);
        if !own && !manifest.processes.contains_key(unit) {
            return None;
        }
        Some(
            self.phase
                .state_dir()
                .join("logs")
                .join(id.as_str())
                .join(format!("{unit}.{MAIN}.log")),
        )
    }
}

/// Returns the first app of `report` whose start failed, which ended `up`.
fn failed_app(report: &Report) -> Option<&AppReport> {
    report.apps.iter().find(|app| {
        matches!(
            app.outcome,
            AppOutcome::Failed { .. }
                | AppOutcome::Errored { .. }
                | AppOutcome::StartUncertain
                | AppOutcome::Left
        )
    })
}

/// Reports whether an app with `outcome` ran when `up` ended, before it stopped
/// what it had started.
const fn has_started(outcome: &AppOutcome) -> bool {
    matches!(
        outcome,
        AppOutcome::Started | AppOutcome::Restarted | AppOutcome::AlreadyRunning
    )
}

/// Returns the names of the apps of `report` that `up` did not reach, in order.
fn not_started(report: &Report) -> impl Iterator<Item = String> {
    report
        .apps
        .iter()
        .filter(|app| matches!(app.outcome, AppOutcome::NotStarted))
        .map(|app| app.app.as_str().to_owned())
}

/// Returns the last [`QUOTED_LINES`] lines of `text` that are not blank.
fn last_of(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(QUOTED_LINES)
        .map(str::to_owned)
        .collect();
    lines.reverse();
    lines
}

#[cfg(test)]
mod tests;
