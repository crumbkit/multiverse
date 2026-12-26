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
//! `child` holds [`run`], `request` what a caller asks for, `finished` how
//! the command ended, `output` the joining of its output into lines, and
//! `sandbox` the sandbox of a host command.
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
use std::process::Command;
use std::time::Instant;

use crumbkit_process::{RunError, Status};

use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::exec::{ContainerExec, exec_command};
use crate::engine::keeper::{check_inherited, check_resolved};
use crate::engine::run::{Settings, process_dir};
use crate::env::EnvironmentSource;
use crate::error::{NotRunnable, PhaseError};
use crate::name::{AppName, ProcessName, VariableName};
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind};
use crate::record::store::RunStore;
use crate::sandbox::{launcher_command, sandboxed_environment};
use crate::source::Source;

mod child;
mod finished;
mod output;
mod request;
mod sandbox;
#[cfg(test)]
mod tests;

pub use self::child::exec_runs_in_own_group;
use self::child::reaches_terminal;
pub(crate) use self::child::{Session, Stop, run};
use self::finished::never_started;
pub use self::finished::{ExecFinished, ExecOutcome};
pub use self::request::{ExecIo, ExecOutput, ExecRequest};
pub(crate) use self::sandbox::sandboxed;
use self::sandbox::{is_sandboxed, sandbox};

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
