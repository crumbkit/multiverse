//! The sentence that each failure of phase prints.

use std::fmt;

use super::{NotRunnable, Operation, PhaseError};
use crate::printable::in_quotes;

impl fmt::Display for NotRunnable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Release => "phase does not download and verify a release yet",
            Self::CheckoutBuild => "phase does not build a checkout's program yet",
        })
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Status => "status",
            Self::Logs => "logs",
            Self::Sweep => "sweep",
            Self::Exec => "exec",
            Self::Restart => "restart",
        })
    }
}

impl fmt::Display for PhaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt { operation } => {
                write!(
                    formatter,
                    "phase cannot {operation} yet, because it is not built"
                )
            }
            Self::Environment { app, .. } => {
                write!(formatter, "the environment of {app} could not be resolved")
            }
            Self::Busy { workspace, waited } => write!(
                formatter,
                "another operation held the lifecycle lock of the workspace {workspace} for {} ms",
                waited.as_millis()
            ),
            Self::RecordUnreadable {
                workspace,
                path,
                reason,
            } => write!(
                formatter,
                "the run record of the workspace {workspace} at {} cannot be read: {reason}",
                in_quotes(&path.display())
            ),
            Self::NewerRecord {
                workspace, schema, ..
            } => write!(
                formatter,
                "a newer phase wrote the run record of the workspace {workspace} as {schema}; upgrade phase to manage it",
                schema = in_quotes(&schema)
            ),
            Self::GrantsUnreadable { path, reason } => write!(
                formatter,
                "the grant file {} cannot be read: {reason}; repair it, or move it away so that the next up asks about every unit again",
                in_quotes(&path.display())
            ),
            Self::NewerGrants { path, schema } => write!(
                formatter,
                "a newer phase wrote the grant file {} as {schema}; upgrade phase to use it",
                in_quotes(&path.display()),
                schema = in_quotes(&schema)
            ),
            Self::GrantsBusy { path, waited } => write!(
                formatter,
                "another grant held the lock {} for {} ms",
                in_quotes(&path.display()),
                waited.as_millis()
            ),
            Self::StateUnwritable { path, .. } => {
                write!(
                    formatter,
                    "phase cannot write {}",
                    in_quotes(&path.display())
                )
            }
            Self::LogUnreadable { path, .. } => {
                write!(
                    formatter,
                    "phase cannot read the log {}",
                    in_quotes(&path.display())
                )
            }
            Self::ProcessTable { message } => {
                write!(
                    formatter,
                    "phase cannot read or signal processes: {message}"
                )
            }
            Self::KeeperUnstartable {
                app,
                process,
                reason,
            } => write!(
                formatter,
                "the keeper of {app}/{process} could not start: {reason}"
            ),
            Self::ProcessUnstartable {
                app,
                process,
                reason,
            } => write!(
                formatter,
                "the process {app}/{process} could not start: {reason}"
            ),
            Self::NotRunnable { app, reason } => {
                write!(formatter, "phase cannot run {app}: {reason}")
            }
            Self::UnknownTarget { target } => {
                write!(formatter, "the plan has no {target}")
            }
            Self::ExecUnstartable {
                app,
                process,
                reason,
            } => write!(
                formatter,
                "the command in the context of {app}/{process} could not start: {reason}"
            ),
            Self::ExecNeedsTerminal { app, process } => write!(
                formatter,
                "{app}/{process} runs under the sandbox, and a sandboxed command cannot have the terminal yet; run it with no terminal on its standard input, output or error, since a relay of the terminal is not built yet"
            ),
            Self::Unplanned { workspace, object } => write!(
                formatter,
                "the run record of the workspace {workspace} does not name {object}"
            ),
        }
    }
}
