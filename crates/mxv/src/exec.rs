//! `mxv exec`, which runs a one-off command in a workspace, or in the
//! context of a running process or container of a workspace, as
//! `docker compose exec` does for a compose service, and its failures.
//!
//! A command with no unit runs on the host through the path of a mise task
//! of `mxv run`, so it receives the workspace's ports and every service's
//! variables, and takes a place from deadband unless `--no-gate` is given.
//! A host process's command runs in the process's directory with its
//! variables and its sandbox. A container's command runs inside the
//! container through `docker exec`. mxv exits with the command's exit
//! code, or with 128 plus the number of the signal that ended it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crumbkit::{Call, Code, Failure, Recovery, Run, Sink, Then};
use multiverse::phase::{Cancel, ChildStatus};
use multiverse::{
    AgentMarker, Exec, ExecEnd, ExecTarget, TaskEnd, TaskHome, TaskServices, TaskStart, in_quotes,
    printable,
};

use crate::caller::CONTAINER_GOES;
use crate::cli::ExecArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::steps::retry_after;
use crate::processes;
use crate::run::{narrowed, run_start};
use crate::run_failures::{RunFailure, Start};
use crate::signals::{Cancelling, Kind};

#[cfg(test)]
mod tests;

/// The code of a command for a process or container that does not run.
pub const PROCESS_NOT_RUNNING: Code = Code::from_spelling("mxv::process::not_running");
/// The code of a command that could not start in a process's context.
pub const EXEC_UNSTARTABLE: Code = Code::from_spelling("mxv::exec::unstartable");
/// The code of a command for a sandboxed process whose standard input,
/// output or error is a terminal.
pub const EXEC_SANDBOXED_TERMINAL: Code = Code::from_spelling("mxv::exec::sandboxed_terminal");

/// Why `--json` and `--fields` are refused, which ends each refusal's
/// message.
const TEXT_ONLY: &str = "mxv exec hands the terminal to the command";

/// A failure of `mxv exec` that the other process verbs do not have.
#[derive(Debug, Failure)]
pub(crate) enum ExecFailure {
    /// The process or container does not run, so no command runs in its
    /// context.
    #[failure(
        code = PROCESS_NOT_RUNNING,
        recovery = Recovery::after(
            CONTAINER_GOES,
            Then::Run(
                Call::new(&["up"])
                    .value("workspace", workspace)
                    .value("processes", process)
            )
        ),
        field(workspace = workspace, process = process)
    )]
    NotRunning {
        /// The workspace's name.
        workspace: String,
        /// The process or container.
        process: String,
    },
    /// The command could not start in the process's context.
    #[failure(
        code = EXEC_UNSTARTABLE,
        recovery = retry_after(format!(
            "check that the command's program exists on the PATH of {}, such as by installing it",
            in_quotes(process)
        )),
        field(workspace = workspace, process = process, reason = reason)
    )]
    Unstartable {
        /// The workspace's name.
        workspace: String,
        /// The process or container.
        process: String,
        /// Why, in phase's words.
        reason: String,
    },
    /// The command, which names no unit, could not start in the workspace.
    #[failure(
        code = EXEC_UNSTARTABLE,
        recovery = retry_after("check that the command's program exists on the PATH that mxv gives it, such as by installing it"),
        field(workspace = workspace, reason = reason)
    )]
    UnstartableInWorkspace {
        /// The workspace's name.
        workspace: String,
        /// Why, in phase's words.
        reason: String,
    },
    /// The process runs under the sandbox, and the command's standard
    /// input, output or error is a terminal.
    #[failure(
        code = EXEC_SANDBOXED_TERMINAL,
        hint = "run the command with no terminal on its standard input, output and error, such as with `</dev/null 2>&1 | cat` after it",
        field(workspace = workspace, process = process)
    )]
    SandboxedTerminal {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
    },
    /// The caller passed `--json`, and the command's output is the
    /// command's own.
    #[failure(
        code = crumbkit::codes::CLI_USAGE,
        hint = "run the command without --json to read its output",
        field(argument = "--json")
    )]
    JsonRefused,
}

impl fmt::Display for ExecFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning { workspace, process } => write!(
                formatter,
                "{} of the workspace {workspace} is not running, so mxv runs no command in its context",
                in_quotes(process)
            ),
            Self::Unstartable {
                process, reason, ..
            } => write!(
                formatter,
                "the command could not start in the context of {}: {}",
                in_quotes(process),
                printable(reason)
            ),
            Self::UnstartableInWorkspace { workspace, reason } => write!(
                formatter,
                "the command could not start in the workspace {workspace}: {}",
                printable(reason)
            ),
            Self::SandboxedTerminal { process, .. } => write!(
                formatter,
                "{process} runs under the sandbox, and a command in its context cannot have the terminal, so mxv refuses a command whose standard input, output or error is a terminal"
            ),
            Self::JsonRefused => write!(formatter, "--json is not available, because {TEXT_ONLY}"),
        }
    }
}

impl std::error::Error for ExecFailure {}

/// Returns the exit number that mxv ends with after a command that ended
/// with `status`: 128 plus the number of the signal that ended it, as a
/// shell reports it, and otherwise its exit code. A number that does not
/// fit an exit code, which no Unix status gives, is 1.
pub(crate) fn exit_number(status: ChildStatus) -> u8 {
    u8::try_from(status.shell_code()).unwrap_or(1)
}

/// Returns the failure of a command whose run in the context of `process`
/// of `workspace` ended with `end` without an exit status, or the status.
pub(crate) fn ended(
    workspace: &str,
    process: &str,
    end: ExecEnd,
) -> Result<ChildStatus, ExecFailure> {
    let workspace = workspace.to_owned();
    let process = process.to_owned();
    match end {
        ExecEnd::Exited(status) => Ok(status),
        ExecEnd::NotRunning => Err(ExecFailure::NotRunning { workspace, process }),
        ExecEnd::Unstartable { reason } => Err(ExecFailure::Unstartable {
            workspace,
            process,
            reason,
        }),
        ExecEnd::NeedsTerminal => Err(ExecFailure::SandboxedTerminal { workspace, process }),
    }
}

/// Where a command with no unit runs, and which ports get their short names.
#[derive(Debug, PartialEq, Eq)]
struct Place {
    /// The directory that `dir` is relative to.
    root: PathBuf,
    /// The directory that the command runs in, relative to `root`.
    dir: PathBuf,
    /// The ports of the checkout that the command runs in, as
    /// [`TaskHome::own_ports`] holds them.
    own_ports: BTreeMap<String, String>,
}

/// Returns where a command with no unit runs, from the places that hold the
/// workspace's tasks, the workspace's directory `workspace` and the directory
/// `current` that decides it, which is `None` when `--repo` names the
/// checkout or the current directory cannot be read.
///
/// A directory inside a checkout runs there, and paths are compared after
/// resolving symlinks. Otherwise a single place runs at its top, which is
/// the checkout that `--repo` chose or a workspace's only checkout, and any
/// other workspace runs in its directory with every port in the longer form.
fn place_of(homes: &[TaskHome], workspace: &Path, current: Option<&Path>) -> Place {
    let current = current.and_then(|dir| dir.canonicalize().ok());
    let inside = current.as_deref().and_then(|current| {
        homes
            .iter()
            .filter(|home| home.checkout.is_some())
            .find_map(|home| {
                let root = home.root.canonicalize().ok()?;
                Some((home, current.strip_prefix(root).ok()?.to_path_buf()))
            })
    });
    let top = PathBuf::from(".");
    match (inside, homes) {
        (Some((home, dir)), _) => Place {
            root: home.root.clone(),
            dir: if dir.as_os_str().is_empty() { top } else { dir },
            own_ports: home.own_ports.clone(),
        },
        (None, [only]) => Place {
            root: only.root.clone(),
            dir: top,
            own_ports: only.own_ports.clone(),
        },
        (None, _) => Place {
            root: workspace.to_path_buf(),
            dir: top,
            own_ports: BTreeMap::new(),
        },
    }
}

/// Runs the command that `args` names, in the context of its process or in
/// the workspace when it names none, and returns mxv's exit code: the command's own, or that of mxv's failure.
pub(crate) fn exec(mut output: Run, environment: &Environment, args: &ExecArgs) -> ExitCode {
    let mut sink = Sink::standard();
    if output.is_json() {
        return output.fail(&mut sink, &ExecFailure::JsonRefused);
    }
    if let Some(code) = output.refuse_fields_for_text(&mut sink, TEXT_ONLY) {
        return code;
    }
    match run(environment, args) {
        Ok((status, caught)) => {
            // Only a signal that mxv caught counts as an interruption, so a
            // command that crashed with a signal of its own does not.
            if caught {
                crumbkit::events::interrupted();
            }
            crumbkit::events::ended(exit_number(status), None)
        }
        Err(error) => output.fail(&mut sink, error.failure()),
    }
}

/// Runs the command that `args` names, and returns the command's exit
/// status and whether a signal reached mxv while it ran.
fn run(environment: &Environment, args: &ExecArgs) -> Result<(ChildStatus, bool), crumbkit::Error> {
    match &args.process {
        Some(process) => run_in_process(environment, args, process),
        None => run_in_workspace(environment, args),
    }
}

/// Runs the command that `args` names on the host in its workspace, through
/// the path of a mise task of `mxv run`, and starts no unit.
fn run_in_workspace(
    environment: &Environment,
    args: &ExecArgs,
) -> Result<(ChildStatus, bool), crumbkit::Error> {
    let mut context = processes::context(environment, args.workspace.as_ref(), &[])?;
    processes::refuse_unfinished(&context.workspace, context.runs.mirrors())?;
    let homes = context
        .workspace
        .task_homes()
        .map_err(RunFailure::manifest_of(&context.workspace))?;
    let homes = narrowed(&context.workspace, homes, args.repo.as_ref())?;
    let current = environment.current_dir().filter(|_| args.repo.is_none());
    let place = place_of(&homes, &context.workspace.path, current);
    let start = TaskStart::new(
        place.root,
        place.dir,
        args.command.clone(),
        TaskServices::All,
    )
    .with_own_ports(place.own_ports);
    let workspace = context.workspace.name.to_string();
    match run_start(
        &mut context,
        environment,
        start,
        !args.no_gate,
        Kind::Command,
    )? {
        (TaskEnd::Exited(status), caught) => Ok((status, caught)),
        (TaskEnd::Unstartable { reason }, _) => {
            Err(ExecFailure::UnstartableInWorkspace { workspace, reason }.into())
        }
    }
}

/// Finds the process `process` and runs the command that `args` names in
/// its context, and returns the command's exit status and whether a signal
/// reached mxv while it ran.
fn run_in_process(
    environment: &Environment,
    args: &ExecArgs,
    process: &str,
) -> Result<(ChildStatus, bool), crumbkit::Error> {
    let mut context = processes::context(environment, args.workspace.as_ref(), &[])?;
    // `up`, `down` and `restart` hold mxv's lock for their whole run. exec
    // takes it and lets it go at once, so it waits for them here, where
    // Ctrl-C still ends mxv, and builds the plan from the ports that they
    // stored.
    let lock = context.lock_live()?;
    context.mark(&lock)?;
    drop(lock);
    let manifest = processes::required_manifest(&context)?;
    let workspace = context.workspace.name.to_string();
    let target = context
        .runs
        .exec_target(&context.workspace, &manifest, process)
        .map_err(MxvFailure::from)?;
    let exec = match target {
        ExecTarget::Ready(exec) => exec,
        ExecTarget::UnknownProcess => {
            return Err(RunFailure::UnknownProcess {
                workspace,
                process: process.to_owned(),
            }
            .into());
        }
        ExecTarget::NotRunning => {
            return Err(ExecFailure::NotRunning {
                workspace,
                process: process.to_owned(),
            }
            .into());
        }
        ExecTarget::Unrunnable(unrunnable) => {
            return Err(RunFailure::Unrunnable {
                kind: Box::new(unrunnable.kind),
                workspace,
                unit: unrunnable.unit,
                message: unrunnable.message,
            }
            .into());
        }
        ExecTarget::NotGranted(ask) => {
            let start = Start {
                units: &[process.to_owned()],
                restart: false,
            };
            return Err(RunFailure::not_granted(&workspace, &ask, false, start).into());
        }
    };
    // A person who runs a command in a workspace is using it, so mxv
    // touches it while the command runs.
    let _toucher = context
        .runs
        .keep_touched(&context.workspace.name, processes::TOUCH_EVERY);
    let (end, caught) = hand_over(exec, args.command.clone()).map_err(MxvFailure::from)?;
    Ok((ended(&workspace, process, end)?, caught))
}

/// Returns the mark of the coding agent that runs mxv, or `None` when
/// crumbkit detects none. A command of `mxv exec` or `mxv run` receives it,
/// so an mxv inside the command detects the agent too, and asks it no
/// question that only a person may answer.
pub(crate) fn agent_marker() -> Option<AgentMarker> {
    crumbkit::agent::detect().map(|agent| AgentMarker::new(agent.id()))
}

/// Runs `command` in the context that `exec` holds, with mxv's standard
/// streams, and opens the command's work in [`crate::signals`] while it
/// runs.
///
/// An unsandboxed command with a terminal, as a standard stream or as
/// mxv's controlling terminal, shares mxv's process group, so the
/// terminal's signals reach it directly. A `SIGINT`, `SIGHUP` or `SIGQUIT`
/// that reaches mxv then leaves mxv waiting for the command, and only a
/// `SIGTERM` to mxv sets the cancel flag. One without a terminal runs in a
/// process group of its own, which phase ends when the command exits or is
/// cancelled, and which no signal to mxv's group reaches, so each of the
/// four signals sets the cancel flag. A sandboxed command runs in a session
/// of its own, which the terminal's signals do not reach, so each of the
/// four signals sets the cancel flag.
/// phase then stops the command, and its process group when it has one of
/// its own. A signal that mxv started out ignoring stays ignored in the
/// command, and a signal that mxv takes resets to its default action in
/// the command. After a `SIGTERM`, mxv ends as `SIGTERM` ends it once the
/// command has ended.
///
/// A container's command gets a terminal only when mxv's standard input
/// and output are both terminals, so piped output carries no terminal
/// line endings.
///
/// Returns how the command ended and whether a signal reached mxv while it
/// ran.
fn hand_over(exec: Exec<'_>, command: Vec<String>) -> Result<(ExecEnd, bool), multiverse::Error> {
    let cancel = Cancel::new();
    let terminal = crate::stdin_is_terminal() && crate::stdout_is_terminal();
    let kind = if exec.sandboxed() {
        Kind::SandboxedCommand
    } else {
        Kind::Command.in_own_group(multiverse::phase::exec_runs_in_own_group(terminal))
    };
    let cancelling = Cancelling::open(kind, &cancel);
    let end = exec.run(command, terminal, agent_marker(), &cancel);
    let heard = cancelling.end().heard;
    Ok((end?, heard))
}
