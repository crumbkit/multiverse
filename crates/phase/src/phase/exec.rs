//! Runs a one-off command in the context of a process through [`Phase`].

use std::time::Instant;

use crate::cancel::Cancel;
use crate::engine::exec::{ExecFinished, ExecRequest, ExecSettings};
use crate::env::EnvironmentSource;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::phase::Phase;
use crate::plan::Plan;

impl Phase {
    /// Reports whether [`Phase::exec`] runs a command in the context of
    /// `process` of `app` in `plan` under the sandbox, which it does for a
    /// host app that declares permissions on a machine that offers a
    /// sandbox. Such a command runs in a session of its own, which the
    /// terminal's Ctrl-C does not reach, so the host program sets the
    /// exec's cancel flag on `SIGINT`. Otherwise a command with a terminal
    /// shares the host program's process group, and the host program
    /// leaves the flag alone on `SIGINT`, and a command without one runs in
    /// a process group of its own.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app
    /// or the process.
    pub fn exec_sandboxed(
        &self,
        plan: &Plan,
        app: &AppName,
        process: &ProcessName,
    ) -> Result<bool, PhaseError> {
        crate::engine::exec::sandboxed(plan, app, process)
    }

    /// Runs `request.run`, as separate values that no shell reads, in the
    /// context of `request.process` of `request.app` in `plan`, such as a
    /// delivery script or a test run, and returns how it ended: by itself,
    /// at its deadline or by a cancel, its status, which is its code or the
    /// signal that ended it, and whether processes of its group outlived
    /// it.
    ///
    /// For a host process, the command runs in the process's directory
    /// with the inherited `PATH` and `HOME` and the process's environment,
    /// which `exec` resolves through `env` before `deadline` and checks
    /// for the process's required variables as `up` does. An optional
    /// variable without a value is unset. When the app is sandboxed, the
    /// command runs under the process's own sandbox, through the launcher
    /// that the process's keeper uses, with the sandbox's `TMPDIR`, so it
    /// may read, write, listen and connect only where the process may. The
    /// launcher first starts a session of its own, so a sandboxed command
    /// has no controlling terminal and cannot push input into the caller's
    /// shell. An app that is not sandboxed runs its command unsandboxed.
    /// The process need not be running.
    ///
    /// For a container process, the command runs in the process's
    /// container through `docker exec --interactive`, with `--tty` when
    /// `request.io` says the caller's standard input is a terminal. The
    /// container must be running, and its labels must name the app's
    /// workspace and app. The command receives the variables and secret
    /// files that the container already holds, and no value reaches the
    /// command line. `exec` never starts a container. `docker exec` exits
    /// 125 when it fails itself, 126 when the command cannot be run, such as
    /// a file that is not executable, and 127 when the command is not
    /// found. After one of those, `exec` inspects the container again, and
    /// reports [`PhaseError::NotRunning`] when the container stopped or went
    /// meanwhile, and the status otherwise.
    ///
    /// `exec` writes nothing to the run record, and starts and stops no
    /// app. It first waits for an `up`, `down`, `restart` or `sweep` in
    /// progress to finish, until `deadline`, and then releases the
    /// lifecycle lock before the command starts, so it never blocks those
    /// operations while the command runs. `down` does not know of the
    /// command, so a host command outlives a `down` of its app.
    ///
    /// [`ExecIo::Inherit`](crate::ExecIo::Inherit) says how the command
    /// shares the caller's terminal: an unsandboxed command with a terminal
    /// shares the caller's process group, so Ctrl-C at the terminal reaches
    /// it, and a sandboxed one does not, so the caller sets `cancel` on
    /// `SIGINT`. [`Phase::exec_sandboxed`] says which applies. A command
    /// without a terminal, and one whose output
    /// [`ExecIo::Copied`](crate::ExecIo::Copied) copies, runs in a process
    /// group of its own. When `cancel` is set or
    /// [`ExecRequest::deadline`](crate::ExecRequest::deadline) passes,
    /// `exec` stops the command, and its process group or session when it
    /// has one of its own, with `TERM`, and with `KILL` after the kill
    /// wait. When such a command exits, `exec` stops what is left of its
    /// group too. When `cancel` is set before the command starts, such as
    /// while `exec` waits for an operation in progress, `exec` stops
    /// waiting, starts nothing, and returns a cancelled end with the status
    /// of a command that `TERM` ended.
    ///
    /// A sandboxed command whose sandbox the launcher cannot apply exits
    /// with [`SANDBOX_REFUSED`](crate::keeper::SANDBOX_REFUSED) after it
    /// writes why to standard error.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app
    /// or the process, [`PhaseError::ExecNeedsTerminal`] for a sandboxed
    /// host command when `terminal` holds, when any of the caller's
    /// standard streams that it inherits is a terminal,
    /// [`PhaseError::Busy`] when an operation holds the
    /// lock until `deadline`, [`PhaseError::NotRunnable`] for a host app
    /// whose program comes from a release or a build,
    /// [`PhaseError::Environment`] when a value cannot be resolved or a
    /// required variable is missing, [`PhaseError::NotRunning`] when the
    /// process's container is not running, [`PhaseError::Docker`] when
    /// Docker fails or the container belongs to another workspace or app,
    /// and [`PhaseError::ExecUnstartable`] when the sandbox cannot be built,
    /// the command cannot start, phase cannot wait for it or read its
    /// output, or the output function panics.
    pub fn exec(
        &self,
        plan: &Plan,
        request: ExecRequest,
        env: &dyn EnvironmentSource,
        deadline: Instant,
        cancel: &Cancel,
    ) -> Result<ExecFinished, PhaseError> {
        let containers = self.containers();
        let engine = self.engine(&containers);
        crate::engine::exec::exec(
            &ExecSettings {
                settings: engine.settings,
                docker_environment: self.docker_environment.as_ref(),
                labels: &self.labels,
            },
            plan,
            request,
            env,
            deadline,
            cancel,
        )
    }
}
