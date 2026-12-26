//! The sentence that each failure of phase prints.

use std::fmt;

use super::{NotRunnable, Operation, PhaseError, VolumeOwnerProblem};
use crate::name::AppName;
use crate::printable::in_quotes;
use crate::record::DockerFailure;

impl fmt::Display for NotRunnable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Release => "phase does not download and verify a release yet",
            Self::CheckoutBuild => "phase does not build a checkout's program yet",
            Self::ContainerWorkingDirectory => {
                "phase does not set a container's working directory yet"
            }
            Self::ContainerWithoutImage => "the container app does not run from an image",
            Self::Oneshot => "phase does not run a oneshot process in a container yet",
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

/// Writes why phase could not choose an owner for the volumes of `app`, whose
/// containers run as `user`.
fn fmt_volume_owner(
    formatter: &mut fmt::Formatter<'_>,
    app: &AppName,
    user: Option<&str>,
    problem: &VolumeOwnerProblem,
) -> fmt::Result {
    let user = match user {
        Some(user) => {
            format!(
                "the user {user} that the containers of {app} run as",
                user = in_quotes(&user)
            )
        }
        None => {
            format!("the user named by the image's USER, which the containers of {app} run as,")
        }
    };
    match problem {
        VolumeOwnerProblem::ResolvesToRoot => write!(
            formatter,
            "{user} is uid 0 in its image, so phase does not give the app's volumes to it"
        )?,
        VolumeOwnerProblem::IdNotRun { docker_line } => {
            write!(
                formatter,
                "phase could not resolve {user} to a numeric uid and gid: Docker refused to create or start the helper that runs id in the app's image"
            )?;
            if let Some(line) = docker_line {
                write!(formatter, ": {}", in_quotes(line))?;
            }
        }
        VolumeOwnerProblem::IdFailed { status } => write!(
            formatter,
            "phase could not resolve {user} to a numeric uid and gid: id in the app's image exited with status {status}"
        )?,
        VolumeOwnerProblem::IdUnreadable => write!(
            formatter,
            "phase could not resolve {user} to a numeric uid and gid: id in the app's image did not print one number"
        )?,
    }
    formatter.write_str(
        "; set the app's volume owner to a numeric uid:gid such as 999:999, or to keep to leave its volumes as they are",
    )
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
            Self::Docker { source } => {
                let said = match source.kind() {
                    DockerFailure::Refused => "Docker refused a request of the run",
                    DockerFailure::Unavailable => {
                        "Docker did not answer, so phase cannot tell what is running"
                    }
                };
                write!(formatter, "{said}: {}", source.message())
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
            Self::SecretOwnerUnknown { app, process } => write!(
                formatter,
                "the secret files of {app}/{process} would belong to root; set its secret_owner to the uid:gid the app reads them as, such as 999:999 for an image that switches to user 999, or set its secret_delivery = \"env\""
            ),
            Self::VolumeOwner { app, user, problem } => {
                fmt_volume_owner(formatter, app, user.as_deref(), problem)
            }
            Self::NotRunnable { app, reason } => {
                write!(formatter, "phase cannot run {app}: {reason}")
            }
            Self::UnknownTarget { target } => {
                write!(formatter, "the plan has no {target}")
            }
            Self::NotRunning { app, process } => write!(
                formatter,
                "the container of {app}/{process} is not running, so phase cannot run a command in it; start it with up first"
            ),
            Self::Creating { app, process } => write!(
                formatter,
                "docker may still be creating the container of {app}/{process} for an interrupted up, so phase cannot tell whether it has stopped; stop it again after {} seconds",
                crate::CREATION_WAIT.as_secs()
            ),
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
