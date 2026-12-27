//! The docker failures: the sentence that each prints, and the container
//! that a failed docker command worked on.

use std::fmt;

use super::Error;
use crate::printable::{in_quotes, printable};

/// Writes mxv's sentence `lead` followed by docker's own line, when
/// docker printed one, and otherwise phase's `message` alone, so no words
/// repeat. A failure with neither writes `lead` alone.
fn lead_in(
    formatter: &mut fmt::Formatter<'_>,
    lead: &dyn fmt::Display,
    docker_line: Option<&str>,
    message: &str,
) -> fmt::Result {
    match docker_line {
        Some(line) => write!(formatter, "{lead}: {line}", line = in_quotes(&line)),
        None if message.is_empty() => write!(formatter, "{lead}"),
        None => formatter.write_str(&printable(message)),
    }
}

impl Error {
    /// Writes the text of a docker failure. A failure whose message is
    /// phase's whole sentence prints that sentence alone.
    pub(super) fn fmt_docker(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DockerMissing { .. } => {
                formatter.write_str("the manifest declares containers, and docker is not installed")
            }
            Self::DockerComposeMissing {
                message,
                docker_line,
            } => lead_in(
                formatter,
                &"docker runs, and its compose plugin is not installed",
                docker_line.as_deref(),
                message,
            ),
            Self::DockerNoAddressPool {
                message,
                docker_line,
            } => lead_in(
                formatter,
                &"docker has no free address pool for a container's network",
                docker_line.as_deref(),
                message,
            ),
            Self::DockerUnavailable {
                message,
                docker_line,
            } => lead_in(
                formatter,
                &"the docker daemon does not answer",
                docker_line.as_deref(),
                message,
            ),
            Self::DockerFailed {
                operation,
                container,
                message,
                docker_line,
            } => {
                let lead = match container {
                    Some(container) => {
                        format!(
                            "docker {operation} failed for the container {container}",
                            container = in_quotes(&container)
                        )
                    }
                    None => format!("docker {operation} failed"),
                };
                lead_in(formatter, &lead, docker_line.as_deref(), message)
            }
            Self::DockerForeign { kind, name } => write!(
                formatter,
                "the docker {kind} {} has a name of mxv's, and its labels name another mxv state directory or none, so mxv leaves it alone",
                in_quotes(name)
            ),
            Self::RepositoryNotFound { .. }
            | Self::NoOrigin { .. }
            | Self::OriginRefused { .. }
            | Self::EmptyOrigin { .. }
            | Self::NoDefaultBranch { .. }
            | Self::OriginNoBranch { .. }
            | Self::AddressUnknown { .. }
            | Self::ProgramMissing { .. }
            | Self::CommandFailed { .. }
            | Self::TimedOut { .. }
            | Self::StateUnreadable { .. }
            | Self::Unwritable { .. }
            | Self::CorruptRecord { .. }
            | Self::Inaccessible { .. }
            | Self::MismatchedRecord { .. }
            | Self::RecordMissing { .. }
            | Self::StateChanged { .. }
            | Self::TransitionRefused { .. }
            | Self::MismatchedCheckout { .. }
            | Self::WrongLock { .. }
            | Self::HostMismatch { .. }
            | Self::OtherHost { .. }
            | Self::HostDataTooLarge { .. }
            | Self::HostHookFailed { .. }
            | Self::HostFileUnkeepable { .. }
            | Self::HostFilesTooMany { .. }
            | Self::HostFileTooLarge { .. }
            | Self::HostFilesTooLarge { .. }
            | Self::ArchiveUnfinished { .. }
            | Self::NewerRecord { .. }
            | Self::ProcessUnstartable { .. }
            | Self::ProcessTable { .. }
            | Self::UnsupportedOs { .. }
            | Self::Busy { .. }
            | Self::GrantsBusy { .. }
            | Self::KeychainRefused { .. }
            | Self::DatedNamesTaken { .. }
            | Self::StoppedRestoreHoldsOtherFiles { .. }
            | Self::MirrorBusy { .. }
            | Self::MirrorFetchFailed { .. }
            | Self::SshRefused { .. }
            | Self::TemplateInvalid { .. }
            | Self::TemplateAmbiguous { .. }
            | Self::ManifestUntrusted { .. }
            | Self::NoFreePort { .. }
            | Self::Phase { .. } => Ok(()),
        }
    }
}

impl Error {
    /// Returns this error with `container` as the container that a failed
    /// docker command worked on, when the command named none.
    #[must_use]
    pub(crate) fn naming(self, container: &str) -> Self {
        match self {
            Self::DockerFailed {
                operation,
                container: None,
                message,
                docker_line,
            } => Self::DockerFailed {
                operation,
                container: Some(container.to_owned()),
                message,
                docker_line,
            },
            other @ (Self::RepositoryNotFound { .. }
            | Self::NoOrigin { .. }
            | Self::OriginRefused { .. }
            | Self::EmptyOrigin { .. }
            | Self::NoDefaultBranch { .. }
            | Self::OriginNoBranch { .. }
            | Self::AddressUnknown { .. }
            | Self::ProgramMissing { .. }
            | Self::CommandFailed { .. }
            | Self::TimedOut { .. }
            | Self::StateUnreadable { .. }
            | Self::Unwritable { .. }
            | Self::CorruptRecord { .. }
            | Self::Inaccessible { .. }
            | Self::MismatchedRecord { .. }
            | Self::RecordMissing { .. }
            | Self::StateChanged { .. }
            | Self::TransitionRefused { .. }
            | Self::MismatchedCheckout { .. }
            | Self::WrongLock { .. }
            | Self::HostMismatch { .. }
            | Self::OtherHost { .. }
            | Self::HostDataTooLarge { .. }
            | Self::HostHookFailed { .. }
            | Self::HostFileUnkeepable { .. }
            | Self::HostFilesTooMany { .. }
            | Self::HostFileTooLarge { .. }
            | Self::HostFilesTooLarge { .. }
            | Self::ArchiveUnfinished { .. }
            | Self::NewerRecord { .. }
            | Self::ProcessUnstartable { .. }
            | Self::ProcessTable { .. }
            | Self::UnsupportedOs { .. }
            | Self::Busy { .. }
            | Self::GrantsBusy { .. }
            | Self::KeychainRefused { .. }
            | Self::DatedNamesTaken { .. }
            | Self::StoppedRestoreHoldsOtherFiles { .. }
            | Self::MirrorBusy { .. }
            | Self::MirrorFetchFailed { .. }
            | Self::SshRefused { .. }
            | Self::TemplateInvalid { .. }
            | Self::TemplateAmbiguous { .. }
            | Self::ManifestUntrusted { .. }
            | Self::NoFreePort { .. }
            | Self::DockerMissing { .. }
            | Self::DockerComposeMissing { .. }
            | Self::DockerNoAddressPool { .. }
            | Self::DockerUnavailable { .. }
            | Self::DockerFailed { .. }
            | Self::DockerForeign { .. }
            | Self::Phase { .. }) => other,
        }
    }
}
