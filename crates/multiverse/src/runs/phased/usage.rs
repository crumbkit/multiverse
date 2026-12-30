//! Reads what the units of a workspace use: the processes and containers
//! that may run, the memory of the containers, and the logs.

use std::collections::BTreeSet;
use std::ops::ControlFlow;

use phase::{Cancel, Handle, LineSink, LogLine, LogNote, LogRequest, PhaseError, RunnerKind};

use super::{app, main_process};
use crate::error::Error;
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::{Footprint, Runs};

/// Where [`Runs::logs`] passes a log: each line's text to `pass`, which
/// ends the read when it breaks, and each note about the log to `noted`.
pub struct LogOutput<'a> {
    /// The closure that receives each line.
    pub pass: &'a mut dyn FnMut(String) -> ControlFlow<()>,
    /// The closure that receives each note, such as that the log's
    /// container is gone.
    pub noted: &'a mut dyn FnMut(LogNote),
    /// The most that the last lines of a host process's log may cost in all,
    /// as `cost` counts. When they cost more, only the newest that fit are
    /// passed, after the note [`LogNote::Shortened`].
    pub room: usize,
    /// The closure that returns what printing a line's text costs, which is
    /// at least its length and one more.
    pub cost: &'a dyn Fn(&str) -> usize,
}

impl std::fmt::Debug for LogOutput<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("LogOutput").finish_non_exhaustive()
    }
}

impl LineSink for LogOutput<'_> {
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()> {
        (self.pass)(line.text.to_owned())
    }

    fn room(&self) -> Option<usize> {
        Some(self.room)
    }

    fn cost(&self, line: &LogLine<'_>) -> usize {
        (self.cost)(line.text)
    }

    fn note(&mut self, note: LogNote) {
        (self.noted)(note);
    }
}

impl Runs {
    /// Returns the host processes and containers of `workspace` that
    /// phase runs and that may run.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`].
    pub fn footprint(&self, workspace: &Workspace) -> Result<Footprint, Error> {
        let manifest = self.manifest_of(workspace);
        let mut footprint = Footprint::default();
        for row in self.phase_rows(workspace, manifest.as_ref())?.values() {
            if !row.state.may_run() {
                continue;
            }
            match &row.handle {
                Some(Handle::Pid { pid, .. }) => footprint.pids.push(*pid),
                Some(Handle::Container { id, .. }) => {
                    footprint.containers.push(id.as_str().to_owned());
                }
                _ => {}
            }
        }
        Ok(footprint)
    }

    /// Returns the resident memory of the containers of `footprint`, as
    /// docker measures it. It runs no docker command for a footprint
    /// without containers.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DockerMissing`], [`Error::DockerUnavailable`] and
    /// [`Error::DockerFailed`].
    pub fn container_memory(&self, footprint: &Footprint) -> Result<u64, Error> {
        Ok(phase::container::container_memory(&footprint.containers)?
            .values()
            .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes)))
    }

    /// Returns the names of the processes and containers of `workspace`
    /// that may run, in start order.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`].
    pub fn running(&self, workspace: &Workspace) -> Result<Vec<String>, Error> {
        let mut running = Vec::new();
        let manifest = self.manifest_of(workspace);
        for (name, row) in self.phase_rows(workspace, manifest.as_ref())? {
            if row.state.may_run() && !running.contains(&name) {
                running.push(name);
            }
        }
        Ok(running)
    }

    /// Passes the last `lines` lines of the log of the process or container
    /// `process` of `workspace` to `output`, and with `follow` each later line
    /// until `output.pass` breaks, `cancel` is set or nothing can write to the log.
    /// It returns `false`, and passes nothing, when the workspace knows no process
    /// or container `process`. A note about the log, such as that its container is
    /// gone, goes to `output.noted`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`], [`Error::StateUnreadable`]
    /// when the log cannot be read, and the docker errors.
    pub fn logs(
        &self,
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        process: &str,
        (lines, follow): (usize, bool),
        cancel: &Cancel,
        output: &mut LogOutput<'_>,
    ) -> Result<bool, Error> {
        let known = self.status(workspace, manifest)?;
        if !known.iter().any(|status| status.name == process) {
            return Ok(false);
        }
        let (Some(id), Some(app), Some(main)) = (&workspace.id, app(process), main_process())
        else {
            return Ok(true);
        };
        let mut request = LogRequest::new(app, main);
        (request.follow, request.lines) = (follow, Some(lines));
        request.cancel = Some(cancel.clone());
        match self.phase.logs(id, &request, output) {
            Ok(()) | Err(PhaseError::UnknownTarget { .. }) => Ok(true), // no log yet
            Err(_) if cancel.is_cancelled() => Ok(true),                // the read was stopped
            Err(error) => Err(self.phase_error(id, error)),
        }
    }

    /// Returns the docker containers of `workspace`, running or stopped,
    /// which a removal removes, in name order. It runs no docker command
    /// for a workspace that phase has not run.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when a run directory cannot be
    /// read, and the errors of [`Runs::status`].
    pub fn docker_containers(&self, workspace: &Workspace) -> Result<Vec<String>, Error> {
        let mut containers = BTreeSet::new();
        let manifest = self.manifest_of(workspace);
        for (name, row) in self.phase_rows(workspace, manifest.as_ref())? {
            if row.runner == RunnerKind::Container && row.handle.is_some() {
                containers.insert(name);
            }
        }
        Ok(containers.into_iter().collect())
    }
}
