//! Says why a unit of an `up` did not start: the first app of phase's
//! report that failed, and each unit that waits for one whose secret has no
//! value. `start_problem` words the failure of a unit that phase started.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use phase::{AppName, AppOutcome, Report, StatusRow, WorkspaceId};

use super::start_problem::Failed;
use super::{errored, left};
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::MAIN;
use crate::record::Workspace;
use crate::runs::{ProcessNote, ProcessStatus, Runs, UpOutcome};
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
                        "kept running as it was, because it depends on {needs}, which did not start for want of a secret"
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
        for app in &report.apps {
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
                        errored(code, message, *cause, context.as_ref()).naming(unit)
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
                        not_started: report
                            .apps
                            .iter()
                            .filter(|other| matches!(other.outcome, AppOutcome::NotStarted))
                            .map(|other| other.app.as_str().to_owned())
                            .collect(),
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
