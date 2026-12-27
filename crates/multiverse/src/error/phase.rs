//! Turns a failure that phase reports, for a run or from its container
//! engine, into this crate's [`Error`].

use std::fmt;
use std::io;
use std::path::PathBuf;

use super::Error;
use crate::printable::printable;

/// phase's code of a stop that found no container of a unit while docker may
/// still be creating it for an `up` that was interrupted.
pub const STOP_CREATING: &str = "phase::stop::creating";

/// A failure of phase's container engine is the docker failure of the same
/// kind, so mxv's codes and messages stay those of its docker backend.
impl From<phase::container::ContainerError> for Error {
    fn from(error: phase::container::ContainerError) -> Self {
        use phase::container::ContainerError as Container;
        match error {
            Container::Missing { source, .. } => Self::DockerMissing { source },
            Container::ComposeMissing { message, .. } => Self::DockerComposeMissing {
                docker_line: docker_line(&message),
                message,
            },
            Container::NoAddressPool { message, .. } => Self::DockerNoAddressPool {
                docker_line: docker_line(&message),
                message,
            },
            Container::Unavailable { message, .. } => Self::DockerUnavailable {
                docker_line: docker_line(&message),
                message,
            },
            Container::Failed {
                operation,
                service,
                message,
                ..
            } => Self::DockerFailed {
                operation: operation.to_string(),
                container: service,
                docker_line: docker_line(&message),
                message,
            },
            Container::Foreign { kind, name, .. } => Self::DockerForeign { kind, name },
            Container::Unreadable { path, source, .. } => Self::StateUnreadable { path, source },
            Container::Cancelled { .. } => Self::engine_failed(&error),
            _ => Self::engine_failed(&error),
        }
    }
}

impl Error {
    /// Returns the failure of phase's container engine that has no docker
    /// failure of its own kind, such as a cancelled command, which
    /// `failure` describes. Its message opens by saying what failed.
    pub(super) fn engine_failed(failure: &dyn fmt::Display) -> Self {
        Self::DockerFailed {
            operation: "container engine".to_owned(),
            container: None,
            message: format!("phase's container engine failed: {failure}"),
            docker_line: None,
        }
    }
}

/// A failure of phase is the failure of the same kind that mxv's own
/// runner had, so mxv's codes stay the same where phase reports the same
/// fact, and is [`Error::Phase`] otherwise. phase's lock is not mxv's, so
/// its `Busy` names the run record that phase locks.
impl Error {
    /// Returns the failure of `error`, which phase reported for the
    /// workspace whose run record is `run_record`.
    pub(crate) fn of_phase(error: phase::PhaseError, run_record: PathBuf) -> Self {
        use phase::PhaseError as P;
        let code = error.code();
        match error {
            P::Busy { .. } => Self::Busy { path: run_record },
            P::GrantsBusy { path, .. } => Self::GrantsBusy { path },
            P::RecordUnreadable { path, reason, .. } => Self::StateUnreadable {
                path,
                source: io::Error::other(reason),
            },
            P::StateUnwritable { path, source, .. } => Self::Unwritable { path, source },
            P::LogUnreadable { path, source, .. } => Self::StateUnreadable { path, source },
            P::ProcessTable { message, .. } => Self::ProcessTable { message },
            P::Docker { source, .. } => Self::of_docker_error(&source, code),
            P::ProcessUnstartable { app, reason, .. } => Self::ProcessUnstartable {
                process: app.to_string(),
                source: io::Error::other(reason),
            },
            P::Creating { app, .. } => Self::still_creating(app.as_str()),
            P::NotBuilt { .. }
            | P::Environment { .. }
            | P::NewerRecord { .. }
            | P::GrantsUnreadable { .. }
            | P::NewerGrants { .. }
            | P::KeeperUnstartable { .. }
            | P::SecretOwnerUnknown { .. }
            | P::VolumeOwner { .. }
            | P::NotRunnable { .. }
            | P::UnknownTarget { .. }
            | P::NotRunning { .. }
            | P::ExecUnstartable { .. }
            | P::ExecNeedsTerminal { .. }
            | P::Unplanned { .. } => Self::Phase {
                code: error.code(),
                message: error.to_string(),
            },
            _ => Self::Phase {
                code: error.code(),
                message: error.to_string(),
            },
        }
    }
}

/// Writes the failure of phase with the code `code`, which `message`
/// describes. The message of a container that docker may still be creating is
/// mxv's own, so it stands alone.
pub(super) fn describe(
    formatter: &mut fmt::Formatter<'_>,
    code: &str,
    message: &str,
) -> fmt::Result {
    if code == STOP_CREATING {
        write!(formatter, "{}", printable(message))
    } else {
        write!(
            formatter,
            "phase failed with {code}: {}",
            printable(message)
        )
    }
}

impl Error {
    /// Returns the failure to stop `unit`, whose container docker may still
    /// be creating for an `mxv up` that was interrupted.
    pub(crate) fn still_creating(unit: &str) -> Self {
        let minutes = phase::CREATION_WAIT.as_secs() / 60;
        Self::Phase {
            code: STOP_CREATING,
            message: format!(
                "docker may still be creating the container of {unit} for an interrupted `mxv up`, so mxv cannot tell yet whether {unit} has stopped. If the container exists in {minutes} minutes, mxv removes it. If not, mxv counts {unit} as stopped. Until then mxv keeps the workspace and its volumes."
            ),
        }
    }

    /// Returns the docker failure `source`, which phase reported with the
    /// code `code`, as the docker failure that mxv reported before phase
    /// ran its apps.
    pub(crate) fn of_docker_error(source: &phase::DockerError, code: &'static str) -> Self {
        Self::of_docker(code, source.cause(), source.context(), source.message())
    }

    /// Returns the docker failure that phase reported with the code
    /// `code`, the cause `cause`, the context `context` and the message
    /// `message`, either for a whole run or for one app's outcome.
    ///
    /// The cause chooses the failure, and the context fills it: the docker
    /// command and the compose service of a failed command, the kind and
    /// the name of a foreign object, and docker's own line, which is the
    /// failure's message when docker printed one. Otherwise the message is
    /// phase's. mxv never reads the message. A cancelled command, a
    /// foreign object that phase did not name, and a cause that mxv does
    /// not know, are [`Error::Phase`] with phase's code.
    pub(crate) fn of_docker(
        code: &'static str,
        cause: phase::DockerCause,
        context: &phase::DockerContext,
        message: &str,
    ) -> Self {
        use phase::DockerCause as C;
        let docker_line = context.docker_line.clone();
        let message = docker_line.clone().unwrap_or_else(|| message.to_owned());
        match cause {
            C::DockerMissing => Self::DockerMissing {
                source: io::Error::new(io::ErrorKind::NotFound, message),
            },
            C::ComposeMissing => Self::DockerComposeMissing {
                message,
                docker_line,
            },
            C::DaemonUnavailable => Self::DockerUnavailable {
                message,
                docker_line,
            },
            C::NoAddressPool => Self::DockerNoAddressPool {
                message,
                docker_line,
            },
            C::Foreign => match &context.foreign {
                Some(object) => Self::DockerForeign {
                    kind: docker_kind(object.kind()),
                    name: object.name().to_owned(),
                },
                None => Self::Phase { code, message },
            },
            C::PullFailed | C::Refused | C::TimedOut | C::Unexpected => Self::DockerFailed {
                operation: context.operation.as_deref().unwrap_or("request").to_owned(),
                container: context.service.clone(),
                message,
                docker_line,
            },
            C::Cancelled | C::Unknown => Self::Phase { code, message },
            _ => Self::Phase { code, message },
        }
    }
}

/// Returns `message`, docker's line in an error of phase's container
/// engine, as docker's own line, or `None` when it is empty.
fn docker_line(message: &str) -> Option<String> {
    (!message.is_empty()).then(|| message.to_owned())
}

/// Returns the name of the docker object kind `kind`, such as `volume`.
fn docker_kind(kind: phase::DockerKind) -> &'static str {
    match kind {
        phase::DockerKind::Container => "container",
        phase::DockerKind::Volume => "volume",
        phase::DockerKind::Network => "network",
        phase::DockerKind::Unknown => "object",
        _ => "object",
    }
}
