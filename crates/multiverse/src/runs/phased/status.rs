//! Reads the state of each unit of a workspace from phase's status rows.

use std::collections::BTreeMap;

use phase::{Handle, RunnerKind, StatusRow, UnknownReason};

use crate::error::Error;
use crate::manifest::{Manifest, Unit};
use crate::record::Workspace;
use crate::runs::port_assignment::received;
use crate::runs::{ExitReason, Kind, ProcessState, ProcessStatus, Runs};

/// Returns the process id of a status row's handle, or `None` for a
/// container or a row without a handle.
pub(super) const fn pid(row: &StatusRow) -> Option<u32> {
    match &row.handle {
        Some(Handle::Pid { pid, .. }) => Some(*pid),
        _ => None,
    }
}

/// Returns the state that mxv reports for the phase row `row`.
pub(super) fn state_of(row: &StatusRow) -> ProcessState {
    use phase::ProcessState as Phase;
    let pid = pid(row);
    match row.state {
        Phase::Ready | Phase::Running | Phase::Paused => ProcessState::Running { pid },
        Phase::Starting => ProcessState::Starting { pid },
        Phase::Stopping => ProcessState::Stopping { pid },
        Phase::Restarting => ProcessState::Restarting,
        Phase::Completed => ProcessState::Exited {
            code: Some(0),
            signal: None,
            reason: None,
        },
        Phase::Exited {
            reason: Some(_), ..
        } => ProcessState::Exited {
            code: None,
            signal: None,
            reason: Some(ExitReason::Unrecorded),
        },
        Phase::Exited { code, signal, .. } => {
            let (code, signal) = ended(row.runner == RunnerKind::Host, code, signal);
            ProcessState::Exited {
                code,
                signal,
                reason: None,
            }
        }
        Phase::Unknown { reason, .. } => ProcessState::Unknown {
            reason: describe_unknown(reason),
        },
        Phase::Stopped => ProcessState::Stopped,
        _ => ProcessState::Stopped,
    }
}

/// Returns whether phase has seen the process of the phase row `row`
/// ready since it last started, or `None` when it does not run.
pub(super) fn ready_of(row: &StatusRow) -> Option<bool> {
    use phase::ProcessState as Phase;
    match row.state {
        Phase::Ready => Some(true),
        Phase::Running | Phase::Paused | Phase::Starting | Phase::Restarting => Some(false),
        Phase::Stopping
        | Phase::Stopped
        | Phase::Completed
        | Phase::Exited { .. }
        | Phase::Unknown { .. } => None,
        _ => None,
    }
}

/// Returns the exit code and the signal that a shell's `code` means: a code
/// from 129 to 192 is 128 plus the number of the signal that ended the
/// program.
fn code_and_signal(code: Option<i32>) -> (Option<i32>, Option<i32>) {
    match code {
        Some(code) if (129..=192).contains(&code) => (None, Some(code - 128)),
        code => (code, None),
    }
}

/// Returns the exit code and the signal that mxv reports for a process
/// that phase saw end with `code` or `signal`, which is a host process
/// when `host`. A host process that runs a shell, such as `sh -c`, may end
/// with a code from 129 to 192, which mxv reads as 128 plus the number of
/// the signal that ended the shell's program. A container's code stays the one docker reports.
pub(super) fn ended(
    host: bool,
    code: Option<i32>,
    signal: Option<i32>,
) -> (Option<i32>, Option<i32>) {
    match signal {
        Some(signal) => (None, Some(signal)),
        None if host => code_and_signal(code),
        None => (code, None),
    }
}

/// Returns why phase cannot tell what a process is doing, as a sentence
/// that a row prints.
const fn describe_unknown(reason: UnknownReason) -> &'static str {
    match reason {
        UnknownReason::Unreadable => {
            "phase may not read the process that its run record names, so it cannot tell whether the process is its own"
        }
        UnknownReason::Unsignallable => "the run record names a process that phase never signals",
        UnknownReason::DockerUnavailable => {
            "docker did not answer, so phase cannot tell whether the container runs"
        }
        UnknownReason::UnrecognisedState => {
            "docker reported a container status that phase does not know"
        }
        UnknownReason::LeaderGone => {
            "the process has ended and left members in its process group, and nothing proves that the group is still the one phase started"
        }
        _ => "phase cannot tell what the unit is doing",
    }
}

impl Runs {
    /// Returns the host ports that the unit `name` of `manifest` receives
    /// in `workspace`, by variable name for a process and by port name for
    /// a container.
    fn unit_ports(
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        name: &str,
    ) -> BTreeMap<String, u16> {
        match manifest.and_then(|manifest| manifest.unit(name)) {
            Some(Unit::Process(process)) => received(workspace, process),
            Some(Unit::Container(container)) => container
                .ports
                .iter()
                .filter_map(|published| {
                    workspace
                        .ports
                        .get(&published.port)
                        .map(|number| (published.port.clone(), *number))
                })
                .collect(),
            None => BTreeMap::new(),
        }
    }

    /// Returns the rows of phase's status of `workspace`, by app, which
    /// are empty before the workspace's first `up` under phase.
    pub(super) fn phase_rows(
        &self,
        workspace: &Workspace,
        manifest: Option<&Manifest>,
    ) -> Result<BTreeMap<String, StatusRow>, Error> {
        let Some(id) = &workspace.id else {
            return Ok(BTreeMap::new());
        };
        let built = manifest.and_then(|manifest| self.plan(workspace, manifest));
        let status = self
            .phase
            .status(id, built.as_ref().map(|built| &built.plan))
            .map_err(|error| self.phase_error(id, error))?;
        Ok(status
            .rows
            .into_iter()
            .map(|row| (row.app.as_str().to_owned(), row))
            .collect())
    }

    /// Returns the status of the unit `name` from phase's row `row`, or
    /// as stopped without one.
    pub(super) fn phase_unit_status(
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        name: &str,
        row: Option<&StatusRow>,
    ) -> ProcessStatus {
        let kind = match (manifest.and_then(|manifest| manifest.unit(name)), row) {
            (Some(Unit::Container(_)), _) => Kind::Container,
            (Some(Unit::Process(_)), _) => Kind::Process,
            (None, Some(row)) if row.runner == RunnerKind::Container => Kind::Container,
            (None, _) => Kind::Process,
        };
        ProcessStatus {
            name: name.to_owned(),
            kind,
            state: row.map_or(ProcessState::Stopped, state_of),
            ports: Self::unit_ports(workspace, manifest, name),
            log: row.and_then(|row| row.log.clone()),
            ready: row.and_then(ready_of),
            sandbox: row
                .and_then(|row| row.sandbox.as_ref())
                .map(ToString::to_string),
            notes: Vec::new(),
        }
    }

    /// Returns the units that `status` reports: the apps of the manifest's
    /// services, then the manifest's units in start order, then those that
    /// only phase's rows name, in name order.
    pub(super) fn phase_known(
        manifest: Option<&Manifest>,
        rows: &BTreeMap<String, StatusRow>,
    ) -> Vec<String> {
        let mut names = manifest.map(Manifest::service_apps).unwrap_or_default();
        let units = manifest.map(Manifest::units_in_order).unwrap_or_default();
        names.extend(units.into_iter().map(String::from));
        for name in rows.keys() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
    }

    /// Returns the processes and containers of `workspace` and their
    /// states: the manifest's in start order, then any other that phase's
    /// run record names. Without a manifest it reports only those that a
    /// record names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`], [`Error::CorruptRecord`] or
    /// [`Error::NewerRecord`] for a record that cannot be read, and
    /// [`Error::ProcessTable`] when the process table cannot be read.
    pub fn status(
        &self,
        workspace: &Workspace,
        manifest: Option<&Manifest>,
    ) -> Result<Vec<ProcessStatus>, Error> {
        let rows = self.phase_rows(workspace, manifest)?;
        Ok(Self::phase_known(manifest, &rows)
            .iter()
            .map(|name| Self::phase_unit_status(workspace, manifest, name, rows.get(name)))
            .collect())
    }
}
