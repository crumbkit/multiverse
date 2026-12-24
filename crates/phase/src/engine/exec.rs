//! `exec`: runs a one-off command, such as a delivery script or a test run,
//! in the context of one process of an app.
//!
//! The module has two parts. The first builds the command in the
//! process's context. A host process's command receives the process's
//! resolved environment, checked as a start checks it, its working
//! directory, `PATH` and `HOME`, and, when its app is sandboxed, the same
//! sandbox through the same launcher that the process's keeper uses, with
//! the environment that the keeper gives a sandboxed app. A container
//! process's command is a `docker exec` into the process's running
//! container. The second part, [`run`], runs a built command through
//! `crumbkit_process::run` with the caller's streams, or with its output
//! copied to a function that the caller gives, until it ends, the caller
//! cancels or its deadline passes, and returns how it ended.
//!
//! `run` knows nothing of apps, and the builders know nothing of terminals,
//! so a later caller without a terminal, such as an init step that `up`
//! runs once a process's dependencies are ready, can build the same
//! command and run it with its output in a log.
//!
//! `exec` is no lifecycle operation. It writes nothing to the run record,
//! starts and stops no app, and does not hold the lifecycle lock while the
//! command runs. It takes the lock once and releases it at once, so it
//! waits for an `up`, `down`, `restart` or `sweep` in progress to finish
//! and then sees the containers that operation left. A cancel ends that
//! wait, and then nothing starts. Holding the lock
//! while the command runs would block every `up` and `down` of the
//! workspace, and every keeper's record of a restart, for as long as a
//! test run or a shell lasts. A shared lock would block them the same way,
//! since they all take it exclusively.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crumbkit_process::{
    Capture, ChildFinished, Escalation, Input, Outcome, RunError, RunOptions, Scope, Signal, Status,
};

use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::exec::{ContainerExec, exec_command};
use crate::engine::keeper::{KeeperCommand, check_inherited, check_resolved};
use crate::engine::run::{SandboxScope, Settings, app_ports, process_dir, process_sandbox};
use crate::env::EnvironmentSource;
use crate::error::{NotRunnable, PhaseError};
use crate::name::{AppName, ProcessName, VariableName};
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind};
use crate::record::store::RunStore;
use crate::sandbox::{grant_program, launcher_command, sandboxed_environment};
use crate::source::Source;

#[cfg(test)]
mod tests;

/// The command that [`Phase::exec`](crate::Phase::exec) runs, and the
/// process whose context it runs in.
#[derive(Debug)]
#[non_exhaustive]
pub struct ExecRequest {
    /// The app.
    pub app: AppName,
    /// The process of the app whose context the command runs in.
    pub process: ProcessName,
    /// The command's program and arguments, each a separate value that no
    /// shell reads.
    pub run: Vec<String>,
    /// The command's standard streams.
    pub io: ExecIo,
    /// The variables that the command receives beside the process's own,
    /// such as the thread counts that a job gets from a machine-wide
    /// scheduler. A variable that the process's plan already declares keeps
    /// its declared value. A value here is passed on `docker exec`'s command
    /// line for a container process, so it must hold no secret.
    pub variables: Vec<(VariableName, String)>,
    /// The time at which phase stops the command, with its process group
    /// or session, and reports it as [`ExecOutcome::TimedOut`], or `None`
    /// for a command that may run as long as it likes.
    pub deadline: Option<Instant>,
}

impl ExecRequest {
    /// Returns the request to run `run` in the context of `process` of
    /// `app`, with `io` as its streams.
    #[must_use]
    pub const fn new(app: AppName, process: ProcessName, run: Vec<String>, io: ExecIo) -> Self {
        Self {
            app,
            process,
            run,
            io,
            variables: Vec::new(),
            deadline: None,
        }
    }

    /// Returns the request with `variables` added to the command's
    /// environment, as [`ExecRequest::variables`] describes.
    #[must_use]
    pub fn with_variables(mut self, variables: Vec<(VariableName, String)>) -> Self {
        self.variables = variables;
        self
    }

    /// Returns the request with `deadline` as the time at which phase stops
    /// the command, as [`ExecRequest::deadline`] describes.
    #[must_use]
    pub const fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }
}

/// The function that receives the copied output of an `exec`'s command,
/// as [`ExecIo::Copied`] describes.
pub type ExecOutput = Box<dyn Fn(&[u8]) + Send + Sync>;

/// The standard streams of an `exec`'s command.
#[non_exhaustive]
pub enum ExecIo {
    /// The command shares the caller's standard input, output and error.
    ///
    /// An unsandboxed host command, and the `docker exec` of a container
    /// command, run in the caller's process group when any of the caller's
    /// standard streams is a terminal, when `terminal` holds, or when the
    /// caller's session has a controlling terminal. When the
    /// caller runs in the foreground of that terminal, the command does
    /// too, so the terminal sends Ctrl-C and Ctrl-Z to the caller and the
    /// command alike, and the command may read the terminal. A container's
    /// `docker exec` passes them on. The caller should then catch `SIGINT`
    /// rather than ignore it, because a command inherits an ignored
    /// signal, and should not set the cancel flag from that handler,
    /// because the command has received the Ctrl-C itself. A cancel or the
    /// deadline then stops only the command's own process, so processes
    /// that it started may survive it.
    ///
    /// When none of the caller's standard streams is a terminal and the
    /// caller has no controlling terminal, such as a command whose caller
    /// runs under a service, an agent or a CI job, the command runs in a
    /// process group of its own, which [`exec_runs_in_own_group`] reports.
    /// A cancel or the deadline then ends the whole group, and so does the
    /// command's own exit: a process that it left running in its group is
    /// killed with `KILL` when it exits, with no `TERM` first, and
    /// [`ExecFinished::survivors`] reports that one was. No signal to the
    /// caller's process group reaches such a command, so the caller should
    /// set the cancel flag on `SIGINT`, `SIGHUP` and `SIGQUIT` as well as
    /// on `SIGTERM`.
    ///
    /// A sandboxed host command runs in a session of its own, which its
    /// launcher starts before it applies the sandbox, so the command has no
    /// controlling terminal and cannot push input into the caller's shell.
    /// The terminal's Ctrl-C then reaches only the caller, so the caller
    /// should set the cancel flag on `SIGINT`, and `exec` ends the process
    /// group that the session's leader leads. [`Phase::exec_sandboxed`] tells the
    /// caller which case applies. `exec` refuses a sandboxed host command
    /// with [`PhaseError::ExecNeedsTerminal`] when `terminal` holds, or
    /// when any of the caller's standard input, output and error is a
    /// terminal, which `exec` checks itself. A sandboxed command that
    /// inherited the terminal could read what the user types into it, and
    /// one that runs without it would not get the terminal it expects.
    ///
    /// A command that the cancel flag kills may leave the terminal in the
    /// raw mode that it set, which the caller can reset.
    ///
    /// [`Phase::exec_sandboxed`]: crate::Phase::exec_sandboxed
    Inherit {
        /// Whether the caller's standard input is a terminal. A container
        /// command then runs with a terminal of its own, through `docker
        /// exec --tty`, and a sandboxed host command is refused. The host
        /// program knows this. phase reads no standard stream, and checks
        /// only whether each is a terminal.
        terminal: bool,
    },
    /// The command reads the null device, and phase sends both of its
    /// output streams to `output`, from a pipe each, so no terminal reaches
    /// the command. It runs in a process group of its own, which no
    /// terminal signals, or a sandboxed host command in a session of its
    /// own. A cancel, the deadline and the command's own exit end the whole
    /// group.
    ///
    /// phase gives `output` whole lines, one or more at a time, so a line
    /// of standard output never splits a line of standard error. A line
    /// that grows past 64 KiB without its end is given in parts. Each
    /// stream's last line without an end is given with an end added, once
    /// the command has ended. A line of standard output and a line of standard error can
    /// reach `output` in another order than the command wrote them, because
    /// each stream has a pipe of its own. phase calls `output` from one
    /// thread at a time.
    Copied {
        /// The function that receives the command's output.
        output: ExecOutput,
    },
}

impl ExecIo {
    /// Returns streams that send the command's output to `output`, as
    /// [`ExecIo::Copied`] describes.
    #[must_use]
    pub fn copied(output: impl Fn(&[u8]) + Send + Sync + 'static) -> Self {
        Self::Copied {
            output: Box::new(output),
        }
    }
}

impl fmt::Debug for ExecIo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inherit { terminal } => formatter
                .debug_struct("Inherit")
                .field("terminal", terminal)
                .finish(),
            Self::Copied { .. } => formatter.debug_struct("Copied").finish_non_exhaustive(),
        }
    }
}

/// How a command that [`Phase::exec`](crate::Phase::exec) ran ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecOutcome {
    /// The command ended by itself.
    Ended,
    /// The request's deadline passed, and phase stopped the command.
    TimedOut,
    /// The cancel flag was set, and phase stopped the command, or started
    /// none.
    Cancelled,
}

/// What [`Phase::exec`](crate::Phase::exec) reports of a command that it
/// ran: how it ended, its status, and whether processes outlived it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecFinished {
    /// How the command ended.
    outcome: ExecOutcome,
    /// The command's own status.
    status: Status,
    /// Whether processes of its group still ran when it ended by itself.
    survivors: bool,
}

impl ExecFinished {
    /// Returns how the command ended.
    #[must_use]
    pub const fn outcome(&self) -> ExecOutcome {
        self.outcome
    }

    /// Returns the command's own status: its exit code, or the signal that
    /// ended it. A command that a cancel kept from starting has the status
    /// of a command that `TERM` ended, so a caller handles a cancel before
    /// the start as it handles one just after it.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.status
    }

    /// Returns the command's status as the standard library's type, as
    /// [`exit_status`](crate::exit_status) gives it.
    #[must_use]
    pub fn exit_status(&self) -> ExitStatus {
        crate::exit::exit_status(self.status)
    }

    /// Returns true when the command ended by itself while other processes
    /// of its process group or session still ran, which phase then
    /// stopped. A command in the caller's process group, and one that phase
    /// stopped, give false.
    #[must_use]
    pub const fn survivors(&self) -> bool {
        self.survivors
    }
}

/// Where the command that [`run`] starts stands towards the caller's
/// session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    /// The command runs where its streams put it: in the caller's process
    /// group with [`ExecIo::Inherit`] when a terminal is among them, and in
    /// a group of its own otherwise.
    Caller,
    /// The command starts a session of its own, as the sandbox's launcher
    /// does, so it leads its own process group and has no controlling
    /// terminal.
    Own,
}

/// What `exec` needs besides its request: the settings that a keeper's
/// start also uses, and the environment of the `docker` program.
pub(crate) struct ExecSettings<'a> {
    /// The settings of the engine.
    pub(crate) settings: Settings<'a>,
    /// The only variables of the `docker` program's environment, or `None`
    /// for the host program's whole environment.
    pub(crate) docker_environment: Option<&'a BTreeMap<String, String>>,
    /// The prefix of the keys of the labels of phase's docker objects.
    pub(crate) labels: &'a crate::engine::container::LabelPrefix,
}

/// Runs `request` in its process's context, as the module docs say, and
/// returns how the command ended. When `cancel` is set before the command
/// starts, `exec` stops waiting for the lifecycle lock, starts nothing,
/// and returns a cancelled end with the status of a command that `TERM`
/// ended.
///
/// # Errors
///
/// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app or the
/// process, [`PhaseError::Busy`] when an operation holds the lifecycle lock
/// until `deadline`, the errors of [`host_command`] and of
/// [`exec_command`], and [`PhaseError::ExecUnstartable`] when the command
/// cannot start, phase cannot wait for it or read its output, or the
/// output function panics.
pub(crate) fn exec(
    exec: &ExecSettings<'_>,
    plan: &Plan,
    request: ExecRequest,
    env: &dyn EnvironmentSource,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<ExecFinished, PhaseError> {
    let (app, process) = target(plan, &request.app, &request.process)?;
    if request.run.is_empty() {
        return Err(unstartable(app, process, "the command is empty".to_owned()));
    }
    if is_sandboxed(app) && reaches_terminal(&request.io) {
        return Err(PhaseError::ExecNeedsTerminal {
            app: app.name.clone(),
            process: process.name.clone(),
        });
    }
    // The lock is taken and released at once, so `exec` runs after an
    // operation in progress and blocks none while its command runs.
    let locked = RunStore::new(exec.settings.state_dir).lock_unless(
        plan.id(),
        deadline.saturating_duration_since(now()),
        &|| cancel.is_cancelled(),
    );
    match locked {
        Ok(lock) => drop(lock),
        Err(PhaseError::Busy { .. }) if cancel.is_cancelled() => return Ok(never_started()),
        Err(error) => return Err(error),
    }
    let failed = |error: RunError| unstartable(app, process, run_failure(&error));
    let stop = Stop {
        cancel,
        kill_wait: exec.settings.kill_wait,
        deadline: request.deadline,
    };
    match app.runner {
        RunnerKind::Host => {
            let (mut command, session) = host_command(
                &exec.settings,
                plan,
                app,
                process,
                &request.run,
                env,
                deadline,
            )?;
            add_variables(&mut command, &request.variables);
            run(command, session, request.io, &stop).map_err(failed)
        }
        RunnerKind::Container => {
            // The plan names every variable that mxv's own side declares. A
            // variable that only the image sets is unknown here, so a job
            // variable of that name replaces the image's value. Reading the
            // image's `Env` before each `exec` would close this.
            let variables: Vec<&(VariableName, String)> = request
                .variables
                .iter()
                .filter(|(name, _)| !process.env.contains(name.as_str()))
                .collect();
            let prepared = exec_command(&ContainerExec {
                state_dir: exec.settings.state_dir,
                workspace: plan.id(),
                app: &app.name,
                process: &process.name,
                run: &request.run,
                variables: &variables,
                terminal: matches!(request.io, ExecIo::Inherit { terminal: true }),
                docker_environment: exec.docker_environment,
                labels: exec.labels,
            })?;
            let finished =
                run(prepared.command, Session::Caller, request.io, &stop).map_err(failed)?;
            // docker exits 125 when it fails itself, and 126 or 127 when it
            // cannot run the command, which it also does when the
            // container stopped or went since the inspection.
            if matches!(finished.status, Status::Code(125..=127)) && !prepared.container.runs()? {
                return Err(PhaseError::NotRunning {
                    app: app.name.clone(),
                    process: process.name.clone(),
                });
            }
            Ok(finished)
        }
    }
}

/// The number of `SIGTERM`, the status of a command that a cancel kept from
/// starting.
const SIGTERM: i32 = 15;

/// Returns the end of a command that a cancel kept from starting. Its
/// status is that of a command that `TERM` ended, so a caller handles a
/// cancel before the start as it handles one just after it.
const fn never_started() -> ExecFinished {
    ExecFinished {
        outcome: ExecOutcome::Cancelled,
        status: Status::Signal(SIGTERM),
        survivors: false,
    }
}

/// Returns why a run of a command failed, in words that hold no value of
/// its environment.
fn run_failure(error: &RunError) -> String {
    match error {
        RunError::Start(source) => source.to_string(),
        RunError::Run(source) => format!("{error}: {source}"),
        _ => error.to_string(),
    }
}

/// Sets each of `variables` on `command`, except one that `command`'s
/// environment already sets, so a variable that the process declares, or
/// that phase sets itself, such as `PATH` or a sandbox's `TMPDIR`, keeps its
/// value.
fn add_variables(command: &mut Command, variables: &[(VariableName, String)]) {
    let set: BTreeSet<OsString> = command
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .map(|(name, _)| name.to_os_string())
        .collect();
    for (name, value) in variables {
        if !set.contains(OsStr::new(name.as_str())) {
            command.env(name.as_str(), value);
        }
    }
}

/// Reports whether a command with the streams `io` would hold a terminal.
fn reaches_terminal(io: &ExecIo) -> bool {
    match io {
        ExecIo::Inherit { terminal } => *terminal || caller_has_terminal(),
        // Copied output goes through pipes and the input is the null
        // device, so no terminal reaches the command.
        ExecIo::Copied { .. } => false,
    }
}

/// Reports whether any of the caller's standard input, output and error is
/// a terminal. A sandboxed command that inherited one could read what the
/// user types into it, so `exec` checks the streams themselves rather than
/// trust the caller's flag.
fn caller_has_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/exec.rs asks whether the caller's standard streams are terminals, and reads and writes none of them"
    )]
    let streams = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    streams.0.is_terminal() || streams.1.is_terminal() || streams.2.is_terminal()
}

/// Reports whether the caller's session has a controlling terminal, which a
/// command that it starts can reach through `/dev/tty` even when none of
/// its standard streams is a terminal. Opening `/dev/tty` fails with
/// `ENXIO` in a session without one. The open neither reads nor writes the
/// terminal, and the descriptor closes at once.
fn caller_has_controlling_terminal() -> bool {
    use rustix::fs::{Mode, OFlags};
    rustix::fs::open(
        "/dev/tty",
        OFlags::RDONLY | OFlags::NOCTTY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .is_ok()
}

/// Reports whether `exec` runs a command in the context of `process` of
/// `app` in `plan` under the sandbox, in a session of its own.
///
/// # Errors
///
/// Returns [`PhaseError::UnknownTarget`] when the plan lacks the app or the
/// process.
pub(crate) fn sandboxed(
    plan: &Plan,
    app: &AppName,
    process: &ProcessName,
) -> Result<bool, PhaseError> {
    let (app, _) = target(plan, app, process)?;
    Ok(is_sandboxed(app))
}

/// Reports whether the processes of `app` run under the sandbox: it is a
/// host app that declares permissions, on a machine that offers a sandbox.
/// [`process_sandbox`] builds a sandbox for exactly these.
fn is_sandboxed(app: &AppPlan) -> bool {
    app.runner == RunnerKind::Host
        && app.permissions.is_some()
        && matches!(
            crate::sandbox::platform(),
            crate::sandbox::Platform::Available(_)
        )
}

/// Returns the app and the process that `app` and `process` name in
/// `plan`.
fn target<'p>(
    plan: &'p Plan,
    app: &AppName,
    process: &ProcessName,
) -> Result<(&'p AppPlan, &'p ProcessPlan), PhaseError> {
    let unknown = || PhaseError::UnknownTarget {
        target: format!("{app}/{process}"),
    };
    let app = plan.app(app).ok_or_else(unknown)?;
    let process = app
        .processes
        .iter()
        .find(|found| &found.name == process)
        .ok_or_else(unknown)?;
    Ok((app, process))
}

/// Returns the failure to start a command in the context of `process` of
/// `app`, for `reason`, which holds no environment value.
fn unstartable(app: &AppPlan, process: &ProcessPlan, reason: String) -> PhaseError {
    PhaseError::ExecUnstartable {
        app: app.name.clone(),
        process: process.name.clone(),
        reason,
    }
}

/// Returns the command that runs `run` in the context of the host
/// `process` of `app`: in the process's directory, with only the inherited
/// `PATH` and `HOME` and the process's environment, which it resolves
/// through `env` before `deadline` and checks as a start does. When the
/// app is sandboxed, the command is the launcher of the process's own
/// sandbox, which receives the environment of a sandboxed app as the
/// keeper gives it, and which starts a session of its own. The command does not start here.
///
/// # Errors
///
/// Returns [`PhaseError::NotRunnable`] for an app whose program comes from
/// a release or a build, [`PhaseError::Environment`] when the environment
/// cannot be resolved or lacks a required variable, and
/// [`PhaseError::ExecUnstartable`] when the inherited or resolved names
/// cannot be passed on or the sandbox cannot be built.
pub(crate) fn host_command(
    settings: &Settings<'_>,
    plan: &Plan,
    app: &AppPlan,
    process: &ProcessPlan,
    run: &[String],
    env: &dyn EnvironmentSource,
    deadline: Instant,
) -> Result<(Command, Session), PhaseError> {
    let refuse = |reason| PhaseError::NotRunnable {
        app: app.name.clone(),
        reason,
    };
    match &app.source {
        Source::Release { .. } => return Err(refuse(NotRunnable::Release)),
        Source::Checkout { build: Some(_), .. } => return Err(refuse(NotRunnable::CheckoutBuild)),
        Source::Checkout { build: None, .. } | Source::Image { .. } => {}
    }
    check_inherited(settings.inherited)
        .map_err(|error| unstartable(app, process, error.to_string()))?;
    let environment =
        crate::env::resolve_required(env, &app.name, process, deadline).map_err(|source| {
            PhaseError::Environment {
                app: app.name.clone(),
                source,
            }
        })?;
    check_resolved(&environment.names()).map_err(|reason| unstartable(app, process, reason))?;
    let sandbox = match settings.keeper {
        Some(keeper) => sandbox(settings, plan, app, process, run, keeper)?,
        // Without a keeper program there is no launcher, so an app that
        // needs the sandbox cannot run, and phase refuses it rather than
        // run it unsandboxed.
        None if is_sandboxed(app) => {
            return Err(unstartable(
                app,
                process,
                "the program that links phase gave no keeper program, which launches the sandbox"
                    .to_owned(),
            ));
        }
        None => None,
    };
    let mut command = match &sandbox {
        Some(spec) => launcher_command(spec, run).map_err(|reason| {
            unstartable(
                app,
                process,
                format!("the sandbox cannot be passed to the launcher: {reason}"),
            )
        })?,
        None => {
            let (program, arguments) = run
                .split_first()
                .ok_or_else(|| unstartable(app, process, "the command is empty".to_owned()))?;
            #[expect(
                clippy::disallowed_methods,
                reason = "crates/phase/src/engine/exec.rs builds the command of Phase::exec, which run starts (PROC-1)"
            )]
            let mut command = Command::new(program);
            command.args(arguments);
            command
        }
    };
    command
        .current_dir(process_dir(app, process))
        .env_clear()
        .envs(settings.inherited);
    environment.apply(&mut command);
    let session = match &sandbox {
        Some(spec) => {
            sandboxed_environment(&mut command, &spec.tmp);
            Session::Own
        }
        None => Session::Caller,
    };
    Ok((command, session))
}

/// Returns the sandbox of `process` of `app`, as its keeper builds it but
/// without read of the keeper's own program, with read of the program
/// that `run` names, or `None` when the process runs unsandboxed. From
/// nono 0.82 a sandboxed process on macOS may exec a program only inside a
/// path it may read, as on Linux, so the grant lets the launcher start a
/// program outside the app's paths. [`grant_program`] grants that one
/// file, grants nothing for a file inside a path the app may write, which
/// that path's grant already covers, and refuses one that reaches a
/// protected path, before anything starts.
fn sandbox(
    settings: &Settings<'_>,
    plan: &Plan,
    app: &AppPlan,
    process: &ProcessPlan,
    run: &[String],
    keeper: &KeeperCommand,
) -> Result<Option<crate::sandbox::SandboxSpec>, PhaseError> {
    let ports: BTreeMap<AppName, BTreeSet<u16>> = app_ports(plan);
    let scope = SandboxScope {
        workspace: plan.id(),
        workspace_paths: plan.workspace_paths(),
        ports: &ports,
    };
    // The spec is built as the process's own with no command, so it grants
    // no read of the keeper's program, which the exec does not run. The
    // exec's own program gets its grant below, which covers that same file
    // when the exec names it.
    let commandless = ProcessPlan {
        run: Vec::new(),
        ..process.clone()
    };
    let built = || {
        let mut spec = process_sandbox(settings, &scope, app, &commandless, keeper)?;
        if let (Some(spec), Some(program)) = (&mut spec, run.first()) {
            grant_program(spec, program, &process_dir(app, process))?;
        }
        Ok(spec)
    };
    built().map_err(|error: crate::sandbox::SandboxError| {
        unstartable(
            app,
            process,
            format!("its sandbox cannot be built: {error}"),
        )
    })
}

/// When [`run`] stops a command: the cancel flag, how long it waits after
/// `TERM` before `KILL`, and the deadline.
pub(crate) struct Stop<'a> {
    /// The flag that stops the command.
    pub(crate) cancel: &'a Cancel,
    /// How long the command has to exit after `TERM` before `KILL`.
    pub(crate) kill_wait: Duration,
    /// The time at which the command is stopped, or `None`.
    pub(crate) deadline: Option<Instant>,
}

/// What [`scope`] needs to know of the caller's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Terminals {
    /// Whether any of the caller's standard input, output and error is a
    /// terminal.
    pub(crate) stream: bool,
    /// Whether the caller's session has a controlling terminal.
    pub(crate) controlling: bool,
}

impl Terminals {
    /// Returns what the caller's own streams and session hold.
    fn caller() -> Self {
        Self {
            stream: caller_has_terminal(),
            controlling: caller_has_controlling_terminal(),
        }
    }
}

/// Returns the processes that [`run`] holds and signals for a command
/// whose session is `session` and whose streams are `io`. `terminals`
/// reports the caller's terminal, and is asked only for inherited streams.
///
/// A command that starts its own session, as the sandbox's launcher does,
/// gets [`Scope::Session`], because a process that leads a group cannot
/// start a session. A command that inherits a terminal, as a standard
/// stream or as the caller's controlling terminal, gets [`Scope::Child`]:
/// in a group of its own it would be in the terminal's background, and its
/// first read of the terminal, or its first change to it, would stop it
/// with `SIGTTIN` or `SIGTTOU`. Every other command gets [`Scope::Group`].
pub(crate) fn scope(session: Session, io: &ExecIo, terminals: impl FnOnce() -> Terminals) -> Scope {
    match (session, io) {
        (Session::Own, _) => Scope::Session,
        (Session::Caller, ExecIo::Inherit { terminal }) => {
            let found = terminals();
            if *terminal || found.stream || found.controlling {
                Scope::Child
            } else {
                Scope::Group
            }
        }
        (Session::Caller, ExecIo::Copied { .. }) => Scope::Group,
    }
}

/// Reports whether an unsandboxed command, or a container's `docker exec`,
/// that [`Phase::exec`](crate::Phase::exec) runs with
/// [`ExecIo::Inherit`] and `terminal` runs in a process group of its own.
/// It does when `terminal` is false, none of the caller's standard input,
/// output and error is a terminal, and the caller's session has no
/// controlling terminal, as under a service, an agent or a CI job.
///
/// No terminal signals such a group, so a signal that reaches the caller's
/// process group, such as a `SIGINT` that a supervisor sends to the
/// caller's group, does not reach the command. The caller should then set
/// the cancel flag on `SIGINT`, `SIGHUP` and `SIGQUIT` as well as on
/// `SIGTERM`. A sandboxed command always runs in a session of its own,
/// which [`Phase::exec_sandboxed`](crate::Phase::exec_sandboxed) reports.
#[must_use]
pub fn exec_runs_in_own_group(terminal: bool) -> bool {
    scope(
        Session::Caller,
        &ExecIo::Inherit { terminal },
        Terminals::caller,
    ) == Scope::Group
}

/// Runs `command` through `crumbkit_process::run` with `io` as its streams
/// in the scope that [`scope`] gives, and returns how it ended.
///
/// When the cancel flag of `stop` is set, or its deadline passes, the run
/// sends `TERM` to the processes of its scope, waits up to the kill wait
/// for the command to exit, and then sends `KILL`. Once the command has
/// exited, by itself or not, the run kills what is left of its group or
/// session group with `KILL`, with no `TERM` first, and waits for it, for
/// at most one second (`crumbkit_process::REAP_GRACE`). A command in the caller's process
/// group receives the signals alone, so processes that it started may
/// survive it. When the cancel flag is already set, `run` starts nothing,
/// and returns [`never_started`]'s end.
///
/// With [`ExecIo::Copied`], `run` gives the output function each stream's
/// whole lines as they arrive, and each stream's last line without an end,
/// with an end added, once the command has ended.
///
/// # Errors
///
/// Returns the error of starting the command, such as a program that does
/// not exist, of waiting for it or reading its output, and of an output
/// function that panicked. The command has been stopped and reaped then.
pub(crate) fn run(
    command: Command,
    session: Session,
    io: ExecIo,
    stop: &Stop<'_>,
) -> Result<ExecFinished, RunError> {
    // no limit: a caller that gives no deadline runs its command until it
    // ends or `cancel` stops it; a caller that gives one sets it below.
    let mut options = RunOptions::new()
        .cancel(stop.cancel.runs())
        .escalation(Escalation::default().step(Signal::Terminate, stop.kill_wait))
        .scope(scope(session, &io, Terminals::caller))
        .report_survivors();
    if let Some(deadline) = stop.deadline {
        options = options.deadline(deadline);
    }
    let joiner = match io {
        ExecIo::Inherit { .. } => {
            options = options
                .stdin(Input::Inherit)
                .stdout(Capture::inherit())
                .stderr(Capture::inherit());
            None
        }
        ExecIo::Copied { output } => {
            let joiner = Arc::new(Joiner::new(output));
            let (out, err) = (Arc::clone(&joiner), Arc::clone(&joiner));
            options = options
                .stdin(Input::Null)
                .stdout(Capture::discard())
                .stderr(Capture::discard())
                .stdout_copy(move |chunk| out.add(Stream::Out, chunk))
                .stderr_copy(move |chunk| err.add(Stream::Err, chunk));
            Some(joiner)
        }
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the caller's command runs until it ends or `cancel` stops it, and crates/phase/src/engine/exec.rs starts the command of Phase::exec and waits for it (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options)?;
    // Every thread of the run has ended, so no chunk arrives after this.
    if let Some(joiner) = joiner {
        joiner.finish();
        if joiner.panicked() {
            return Err(RunError::Run(std::io::Error::other(
                "the function that receives the command's output panicked",
            )));
        }
    }
    Ok(finished(&ran))
}

/// Returns phase's report of a run that `crumbkit_process::run` followed to
/// its end.
fn finished(ran: &ChildFinished) -> ExecFinished {
    let outcome = match ran.outcome() {
        Outcome::Ended(_) => ExecOutcome::Ended,
        Outcome::TimedOut => ExecOutcome::TimedOut,
        // The run keeps no output, so no stream passes a limit, and a stop
        // comes only from the cancel flag.
        Outcome::Stopped(_) | _ => ExecOutcome::Cancelled,
    };
    ExecFinished {
        outcome,
        // A run starts no child only when its cancel was already set.
        status: ran.status().unwrap_or(Status::Signal(SIGTERM)),
        survivors: ran.survivors(),
    }
}

/// The most bytes of one stream that [`Joiner`] holds while it waits for
/// the end of a line. A longer line is given in parts.
const MOST_PENDING: usize = 64 * 1024;

/// One output stream of a command.
#[derive(Clone, Copy, Debug)]
enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// Joins the chunks of a command's two output streams into whole lines,
/// and gives them to one output function, one call at a time.
///
/// A call of the output function that panics is caught, and the joiner
/// calls the function no more, so the command runs to its end with its
/// output dropped, and [`run`] reports the panic once it has been reaped.
struct Joiner {
    /// The output function, which the lock lets one thread call at a time.
    output: Mutex<ExecOutput>,
    /// Whether a call of the output function panicked.
    panicked: AtomicBool,
    /// The bytes of standard output after its last line end.
    out: Mutex<Vec<u8>>,
    /// The bytes of standard error after its last line end.
    err: Mutex<Vec<u8>>,
}

impl Joiner {
    /// Returns a joiner that gives its lines to `output`.
    fn new(output: ExecOutput) -> Self {
        Self {
            output: Mutex::new(output),
            panicked: AtomicBool::new(false),
            out: Mutex::new(Vec::new()),
            err: Mutex::new(Vec::new()),
        }
    }

    /// Adds `chunk` of `stream`, and gives the output function every line
    /// of the stream that has ended, or the whole pending text once it
    /// passes [`MOST_PENDING`].
    fn add(&self, stream: Stream, chunk: &[u8]) {
        let mut pending = self.pending(stream);
        pending.extend_from_slice(chunk);
        let whole = if pending.len() > MOST_PENDING {
            pending.len()
        } else {
            match pending.iter().rposition(|byte| *byte == b'\n') {
                Some(last) => last + 1,
                None => return,
            }
        };
        let lines: Vec<u8> = pending.drain(..whole).collect();
        drop(pending);
        self.give(&lines);
    }

    /// Gives the output function what each stream holds after its last
    /// line end, with a line end added, standard output first, so the last
    /// lines of the two streams do not run together.
    fn finish(&self) {
        for stream in [Stream::Out, Stream::Err] {
            let mut rest = std::mem::take(&mut *self.pending(stream));
            if !rest.is_empty() {
                rest.push(b'\n');
                self.give(&rest);
            }
        }
    }

    /// Returns the pending bytes of `stream`.
    fn pending(&self, stream: Stream) -> std::sync::MutexGuard<'_, Vec<u8>> {
        let pending = match stream {
            Stream::Out => &self.out,
            Stream::Err => &self.err,
        };
        // BASE-50: each holder appends or takes bytes in one step, so a
        // panic of the output function, which runs after the lock is
        // released, leaves no half-changed buffer.
        pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reports whether a call of the output function panicked.
    fn panicked(&self) -> bool {
        self.panicked.load(Ordering::SeqCst)
    }

    /// Calls the output function with `bytes`, while no other thread does,
    /// unless an earlier call panicked. A call that panics is caught and
    /// recorded.
    fn give(&self, bytes: &[u8]) {
        // BASE-50: the lock guards no data, only the order of the calls, so
        // a call that panicked leaves nothing to repair.
        let output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        if self.panicked() {
            return;
        }
        // The function is not called again after a panic, so no state that
        // the panic left half-changed is seen again.
        if catch_unwind(AssertUnwindSafe(|| output(bytes))).is_err() {
            self.panicked.store(true, Ordering::SeqCst);
        }
    }
}
