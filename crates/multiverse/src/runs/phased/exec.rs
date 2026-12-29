//! `exec` of a workspace's app, which runs a one-off command in the context
//! of a running unit through phase's `exec`.
//!
//! [`Runs::exec_target`] finds the unit and builds the workspace's plan
//! the way `up` builds it, so the command receives the same variables,
//! directory and sandbox as the unit's process. The caller then reads
//! [`Exec::sandboxed`] to choose how it handles Ctrl-C, and runs the
//! command with [`Exec::run`].

use std::fmt;
use std::time::Duration;

use phase::{
    AppName, Cancel, ChildStatus, ExecFinished, ExecIo, ExecRequest, PhaseError, ProcessName,
    StatusRow, VariableName, WorkspaceId,
};

use super::status::state_of;
use super::{app, main_process};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::{self, Built, Unrunnable};
use crate::record::Workspace;
use crate::runs::{ProcessState, Runs};

#[cfg(test)]
mod tests;

/// How long `exec` and a build wait for an operation in progress to release
/// phase's lifecycle lock, and for the unit's variables to resolve. When it
/// passes, the command does not start and `exec` fails with phase's
/// `phase::lock::busy` or `phase::environment`. It does not cover the
/// running command: `exec` runs without a deadline, and a build's deadline
/// is its own.
pub(super) const EXEC_WAIT: Duration = Duration::from_secs(600);

/// The variable that names the coding agent that runs a process, as
/// agents.md proposes it. `crumbkit::agent::detect` reads it first.
pub(crate) const AI_AGENT: &str = "AI_AGENT";

/// The mark of the coding agent that runs the caller, which [`Exec::run`]
/// and [`PreparedTask::run`](crate::PreparedTask::run) pass to their
/// command as the variable `AI_AGENT`.
///
/// phase clears a command's environment, and with it each variable that
/// identifies the agent. Without the mark, an mxv that the command runs would take
/// the agent for a person, and ask it a question that only a person may
/// answer. The mark holds the agent's id alone, which is fixed text and no
/// secret, and never the agent's session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentMarker {
    /// The agent's id, such as `claude-code`.
    id: &'static str,
}

impl AgentMarker {
    /// Returns the mark of the agent with the id `id`, such as
    /// `claude-code`, as `crumbkit::agent::Agent::id` returns it.
    #[must_use]
    pub const fn new(id: &'static str) -> Self {
        Self { id }
    }

    /// Returns the variable that carries the mark.
    pub(super) fn variable(self) -> Option<(VariableName, String)> {
        Some((AI_AGENT.parse().ok()?, self.id.to_owned()))
    }
}

/// The outcome of [`Runs::exec_target`].
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a command makes one of these and takes it apart at once"
)]
pub enum ExecTarget<'a> {
    /// The unit runs, and [`Exec::run`] runs a command in its context.
    Ready(Exec<'a>),
    /// Neither the manifest nor a run record knows a unit with the name.
    UnknownProcess,
    /// The unit is known and does not run, so `exec` runs nothing.
    NotRunning,
    /// phase cannot run the manifest.
    Unrunnable(Unrunnable),
    /// The unit is a host process whose permissions the grant of its
    /// repository does not cover, so `exec` runs nothing and
    /// asks no question. The ask of the unit is the only one.
    NotGranted(Vec<super::PermissionAsk>),
}

/// A command's context: the running unit of a workspace and the plan that
/// `up` would build for it.
pub struct Exec<'a> {
    /// The run files and the phase that run the command.
    runs: &'a Runs,
    /// The workspace's stable id.
    id: WorkspaceId,
    /// The workspace's plan and its variables.
    built: Built,
    /// The unit's app.
    app: AppName,
    /// The unit's one process.
    process: ProcessName,
    /// Whether the command runs under the unit's sandbox.
    sandboxed: bool,
    /// The secret and generated variables of the unit, which the command does
    /// not receive, each with whether a task that lists it can receive it.
    left_out: Vec<(String, bool)>,
}

impl fmt::Debug for Exec<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Exec")
            .field("id", &self.id)
            .field("app", &self.app)
            .field("process", &self.process)
            .field("sandboxed", &self.sandboxed)
            .finish_non_exhaustive()
    }
}

/// How a command of `mxv exec` or a task of `mxv run` that ran has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandEnd {
    /// Its exit code, or the signal that ended it.
    pub status: ChildStatus,
    /// Whether it ended by itself and left processes running in its process
    /// group, which phase then stopped. It is false for a command in the
    /// caller's process group, whose processes phase leaves alone.
    pub survivors: bool,
}

impl From<ExecFinished> for CommandEnd {
    fn from(finished: ExecFinished) -> Self {
        Self {
            status: finished.status(),
            survivors: finished.survivors(),
        }
    }
}

/// How a command that [`Exec::run`] ran, or tried to run, ended.
#[derive(Debug)]
pub enum ExecEnd {
    /// The command ran, and this says how it ended.
    Exited(CommandEnd),
    /// The unit's container stopped or went before the command started,
    /// or while `docker exec` failed, so the command did not run.
    NotRunning,
    /// The command could not start, such as when its program does not
    /// exist in a host process's context or its sandbox cannot be built.
    Unstartable {
        /// Why, in phase's words, which hold no variable's value.
        reason: String,
    },
    /// The unit runs under the sandbox, and the command's standard input,
    /// output or error is a terminal. phase does not pass a terminal to a
    /// sandboxed command, so the command did not run.
    NeedsTerminal,
}

/// Reports whether the unit of phase's row `row` runs, so a command can
/// run in its context: it is starting, running or ready.
fn running(row: &StatusRow) -> bool {
    matches!(
        state_of(row),
        ProcessState::Running { .. } | ProcessState::Starting { .. }
    )
}

impl Runs {
    /// Returns the context of the running unit `unit` of `workspace`,
    /// whose manifest is `manifest`, in which [`Exec::run`] runs a
    /// command, or the outcome that says why no command can run there.
    ///
    /// The plan is the one that `up` builds from the same manifest and
    /// ports, so a host command receives the same variables, directory and
    /// sandbox as the unit's process. The variables that phase passes
    /// through, such as `PATH`, come from the environment of the caller of
    /// `exec`, which can differ from the one that ran `up`. A unit name
    /// of a workspace with several checkouts carries its checkout's
    /// prefix, as `up` and `logs` take it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`], and [`Error::Phase`] when
    /// phase cannot tell whether the unit runs under the sandbox.
    pub fn exec_target<'a>(
        &'a self,
        workspace: &Workspace,
        manifest: &Manifest,
        unit: &str,
    ) -> Result<ExecTarget<'a>, Error> {
        let declared = manifest.unit(unit).is_some();
        // A workspace without a stable id has never run under phase.
        let Some(id) = workspace.id.clone() else {
            return Ok(if declared {
                ExecTarget::NotRunning
            } else {
                ExecTarget::UnknownProcess
            });
        };
        // `exec` builds the plan once, and phase's status and the command
        // both use it.
        let built = phase_plan::build(&self.inputs(workspace, &id, manifest));
        let row = self
            .phase
            .status(&id, built.as_ref().ok().map(|built| &built.plan))
            .map_err(|error| self.phase_error(&id, error))?
            .rows
            .into_iter()
            .find(|row| row.app.as_str() == unit);
        if !declared && row.is_none() {
            return Ok(ExecTarget::UnknownProcess);
        }
        let (Some(app), Some(process), Some(true)) =
            (app(unit), main_process(), row.as_ref().map(running))
        else {
            return Ok(ExecTarget::NotRunning);
        };
        let built = match built {
            Ok(built) => built,
            Err(unrunnable) => return Ok(ExecTarget::Unrunnable(unrunnable)),
        };
        // A command runs with its unit's permissions, so a unit whose
        // permissions grew since a person granted them runs no command.
        if manifest.processes.contains_key(unit) {
            match self.ask_of(workspace, &id, manifest, std::slice::from_ref(&app))? {
                Ok((asks, _)) if asks.is_empty() => {}
                Ok((asks, _)) => return Ok(ExecTarget::NotGranted(asks)),
                Err(unrunnable) => return Ok(ExecTarget::Unrunnable(unrunnable)),
            }
        }
        // A unit that only phase's run record names, and the manifest no
        // longer declares, is in no plan, so no command can run in its
        // context, and `up` would not start it either.
        let sandboxed = match self.phase.exec_sandboxed(&built.plan, &app, &process) {
            Ok(sandboxed) => sandboxed,
            Err(PhaseError::UnknownTarget { .. }) => return Ok(ExecTarget::UnknownProcess),
            Err(error) => return Err(self.phase_error(&id, error)),
        };
        let left_out = manifest.processes.get(unit).and_then(|process| {
            let inputs = self.inputs(workspace, &id, manifest);
            // The plan read the same file, so a failure here names nothing new.
            let secrets = phase_plan::secrets::of_unit(&inputs, unit, process);
            secrets.ok().flatten()
        });
        let left_out = left_out.map(|secrets| secrets.for_tasks());
        Ok(ExecTarget::Ready(Exec {
            runs: self,
            id,
            built,
            app,
            process,
            sandboxed,
            left_out: left_out.unwrap_or_default(),
        }))
    }
}

impl Exec<'_> {
    /// Returns each secret and generated variable of the unit that the command
    /// does not receive, in name order, and whether a task that lists it can
    /// receive it: its reference is a bind of the starmap file or a source of a
    /// `[secrets.<NAME>]` table, and not one of a `[deployed.*]` table alone.
    #[must_use]
    pub fn left_out(&self) -> Vec<(&str, bool)> {
        let secrets = self.left_out.iter();
        secrets
            .map(|(variable, task)| (variable.as_str(), *task))
            .collect()
    }

    /// Reports whether the command runs under the unit's sandbox, in a
    /// session of its own. The terminal's Ctrl-C then reaches only the
    /// caller, which sets the cancel flag that it passes to
    /// [`Exec::run`]. Otherwise a command with a terminal shares the
    /// caller's process group and receives Ctrl-C itself, and the caller
    /// catches `SIGINT` without setting the flag. A command without a
    /// terminal runs in a process group of its own, which phase ends when
    /// the command exits or is cancelled.
    #[must_use]
    pub const fn sandboxed(&self) -> bool {
        self.sandboxed
    }

    /// Runs `command`, as separate values that no shell reads, in the
    /// unit's context with the caller's standard streams, and returns how
    /// it ended. `terminal` says whether the caller gives the command a
    /// terminal, which mxv does when its standard input and output are
    /// both terminals: a container's command then gets a terminal of its own
    /// through `docker exec --tty`, and a sandboxed host command is
    /// refused with [`ExecEnd::NeedsTerminal`]. `agent` is the coding agent
    /// that runs the caller, which the command receives as `AI_AGENT`
    /// unless the unit declares that variable. When `cancel` is set,
    /// phase stops the command with `TERM`, and with `KILL` after its kill
    /// wait.
    ///
    /// A host command runs outside phase's record, so `mxv down` does not
    /// stop it, and it outlives the unit's process when it runs longer. A
    /// sandboxed command whose sandbox the launcher cannot apply exits with
    /// 78 after it writes why to standard error.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when an `up`, `down` or `restart` of the
    /// workspace holds phase's lock for longer than `exec` waits, the
    /// docker errors, and [`Error::Phase`] for another failure of phase,
    /// such as a variable that cannot be resolved.
    pub fn run(
        self,
        command: Vec<String>,
        terminal: bool,
        agent: Option<AgentMarker>,
        cancel: &Cancel,
    ) -> Result<ExecEnd, Error> {
        let request = ExecRequest::new(
            self.app,
            self.process,
            command,
            ExecIo::Inherit { terminal },
        )
        .with_variables(agent.and_then(AgentMarker::variable).into_iter().collect());
        let deadline = clock::now() + EXEC_WAIT;
        match self.runs.phase.exec(
            &self.built.plan,
            request,
            &self.built.environment,
            deadline,
            cancel,
        ) {
            Ok(finished) => Ok(ExecEnd::Exited(finished.into())),
            Err(PhaseError::NotRunning { .. }) => Ok(ExecEnd::NotRunning),
            Err(PhaseError::ExecUnstartable { reason, .. }) => Ok(ExecEnd::Unstartable { reason }),
            Err(PhaseError::ExecNeedsTerminal { .. }) => Ok(ExecEnd::NeedsTerminal),
            Err(error) => Err(self.runs.phase_error(&self.id, error)),
        }
    }
}
