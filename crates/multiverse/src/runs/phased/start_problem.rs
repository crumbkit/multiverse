//! What [`Runs::up`] reports of a unit that phase could not start, or that
//! did not become ready.

use std::path::PathBuf;

use phase::{StartProblem, StartedBy};

use super::status::{ended, pid};
use crate::error::Error;
use crate::manifest::{Manifest, ReadyCheck, Unit};
use crate::record::Workspace;
use crate::runs::{FailedStart, Runs, UpOutcome, Waited};
use crate::service::PROVISION_APP;

#[cfg(test)]
mod tests;

/// A unit that failed to start, as phase reports it.
pub(super) struct Failed<'a> {
    /// The unit.
    pub(super) unit: &'a str,
    /// Why it failed.
    pub(super) problem: &'a StartProblem,
    /// Which operation had started it.
    pub(super) started_by: StartedBy,
    /// Its log file, or `None` for a container.
    pub(super) log: Option<PathBuf>,
    /// The last lines of its log and the units that did not start.
    pub(super) failed: FailedStart,
    /// The running units that depend on it, or none when phase stopped it.
    pub(super) needed_by: Vec<String>,
}

impl Runs {
    /// Returns the outcome of the unit that `failed` to start.
    pub(super) fn start_problem(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        failed: Failed<'_>,
    ) -> Result<UpOutcome, Error> {
        let Failed {
            unit,
            problem,
            started_by,
            log,
            failed: end,
            needed_by,
        } = failed;
        let number = |port: &str| workspace.ports.get(port).copied().unwrap_or_default();
        Ok(match problem {
            StartProblem::PortTaken { port, holders, .. } => {
                let rows = self.phase_rows(workspace, Some(manifest))?;
                UpOutcome::PortTaken {
                    process: unit.to_owned(),
                    port: port.to_string(),
                    number: number(port.as_str()),
                    holders: rows
                        .iter()
                        .filter(|(_, row)| pid(row).is_some_and(|pid| holders.contains(&pid)))
                        .map(|(name, _)| name.clone())
                        .collect(),
                    failed: end,
                }
            }
            StartProblem::Exited { code, signal, .. } => {
                let (code, signal) = ended(log.is_some(), *code, *signal);
                UpOutcome::Exited {
                    process: unit.to_owned(),
                    code,
                    signal,
                    log,
                    failed: end,
                    started_by,
                }
            }
            StartProblem::ForeignListener { port, holders, .. } => UpOutcome::ForeignListener {
                process: unit.to_owned(),
                port: port.to_string(),
                number: number(port.as_str()),
                pid: holders.first().copied(),
                log,
                failed: end,
                started_by,
                needed_by,
            },
            StartProblem::NotReady { waited, .. } => {
                let ready = manifest.unit(unit).and_then(Unit::ready);
                UpOutcome::NotReady {
                    process: unit.to_owned(),
                    waited: waited_for(workspace, manifest, unit),
                    timeout: ready.map_or(*waited, |ready| ready.timeout),
                    log,
                    failed: end,
                    started_by,
                    needed_by,
                }
            }
            _ => {
                return Err(Error::Phase {
                    code: "phase::start::failed",
                    message: format!("phase could not start {unit}"),
                });
            }
        })
    }
}

/// Returns what `up` waited for before the unit `unit` of `manifest` counted
/// as ready.
fn waited_for(workspace: &Workspace, manifest: &Manifest, unit: &str) -> Waited {
    let ready = manifest.unit(unit).and_then(Unit::ready);
    match ready.map(|ready| &ready.check) {
        Some(ReadyCheck::Log(pattern)) => Waited::Log {
            pattern: pattern.as_str().to_owned(),
        },
        Some(ReadyCheck::Port(port)) => Waited::Port {
            port: port.clone(),
            number: workspace.ports.get(port).copied().unwrap_or_default(),
        },
        None if unit != PROVISION_APP && manifest.service_apps().iter().any(|app| app == unit) => {
            Waited::Service
        }
        // Any other unit that waits without a `ready` table is a oneshot,
        // and phase waits for it to exit.
        None => Waited::Exit,
    }
}
