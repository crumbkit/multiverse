//! Why a command of `mxv exec` cannot run, as a failure with a code and a next
//! step.

use std::fmt;

use crumbkit::{Call, Code, Failure, Recovery, Then};
use multiverse::{in_quotes, printable};

use crate::caller::CONTAINER_GOES;
use crate::exec::TEXT_ONLY;
use crate::failures::steps::retry_after;

/// The code of a command for a process or container that does not run.
pub const PROCESS_NOT_RUNNING: Code = Code::from_spelling("mxv::process::not_running");

/// The code of a command that could not start in a process's context.
pub const EXEC_UNSTARTABLE: Code = Code::from_spelling("mxv::exec::unstartable");

/// The code of a command for a sandboxed process whose standard input,
/// output or error is a terminal.
pub const EXEC_SANDBOXED_TERMINAL: Code = Code::from_spelling("mxv::exec::sandboxed_terminal");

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
