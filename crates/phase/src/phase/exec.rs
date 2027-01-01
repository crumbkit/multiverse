//! Runs a one-off command in the context of a process through [`Phase`].

use std::time::Instant;

use crate::cancel::Cancel;
use crate::engine::exec::{ExecFinished, ExecRequest};
use crate::env::EnvironmentSource;
use crate::error::PhaseError;
use crate::phase::Phase;
use crate::plan::Plan;

impl Phase {
    /// Runs `request.run`, as separate values that no shell reads, in the
    /// context of `request.process` of `request.app` in `plan`, such as a
    /// delivery script or a test run, and returns how it ended: by itself,
    /// at its deadline or by a cancel, its status, which is its code or the
    /// signal that ended it, and whether processes of its group outlived
    /// it.
    ///
    /// The command runs in the process's directory with the inherited
    /// `PATH` and `HOME` and the process's environment, which `exec`
    /// resolves through `env` before `deadline` and checks for the
    /// process's required variables as `up` does. An optional variable
    /// without a value is unset. The process need not be running.
    ///
    /// `exec` writes nothing to the run record, and starts and stops no
    /// app. It first waits for an `up`, `down`, `restart` or `sweep` in
    /// progress to finish, until `deadline`, and then releases the
    /// lifecycle lock before the command starts, so it never blocks those
    /// operations while the command runs. `down` does not know of the
    /// command, so a host command outlives a `down` of its app.
    ///
    /// [`ExecIo::Inherit`](crate::ExecIo::Inherit) says how the command
    /// shares the caller's terminal: a command with a terminal shares the
    /// caller's process group, so Ctrl-C at the terminal reaches it. A
    /// command without a terminal, and one whose output
    /// [`ExecIo::Copied`](crate::ExecIo::Copied) copies, runs in a process
    /// group of its own. When `cancel` is set or
    /// [`ExecRequest::deadline`](crate::ExecRequest::deadline) passes,
    /// `exec` stops the command, and its process group when it has one of
    /// its own, with `TERM`, and with `KILL` after the kill wait. When such
    /// a command exits, `exec` stops what is left of its group too. When
    /// `cancel` is set before the command starts, such as while `exec`
    /// waits for an operation in progress, `exec` stops waiting, starts
    /// nothing, and returns a cancelled end with the status of a command
    /// that `TERM` ended.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app
    /// or the process, [`PhaseError::Busy`] when an operation holds the
    /// lock until `deadline`, [`PhaseError::NotRunnable`] for an app whose
    /// program comes from a release or a build, [`PhaseError::Environment`]
    /// when a value cannot be resolved or a required variable is missing,
    /// and [`PhaseError::ExecUnstartable`] when the command cannot start,
    /// phase cannot wait for it or read its output, or the output function
    /// panics.
    pub fn exec(
        &self,
        plan: &Plan,
        request: ExecRequest,
        env: &dyn EnvironmentSource,
        deadline: Instant,
        cancel: &Cancel,
    ) -> Result<ExecFinished, PhaseError> {
        let engine = self.engine(None);
        crate::engine::exec::exec(&engine.settings, plan, request, env, deadline, cancel)
    }
}
