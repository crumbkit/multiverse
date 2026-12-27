//! The cause behind each [`Error`], as the standard library's
//! [`std::error::Error`] returns it.

use super::Error;

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ProgramMissing { source, .. }
            | Self::StateUnreadable { source, .. }
            | Self::Unwritable { source, .. }
            | Self::ProcessUnstartable { source, .. }
            | Self::NoFreePort { source }
            | Self::Inaccessible { source, .. }
            | Self::DockerMissing { source } => Some(source),
            Self::CorruptRecord { source, .. } => Some(source),
            Self::RepositoryNotFound { .. }
            | Self::NoOrigin { .. }
            | Self::OriginRefused { .. }
            | Self::EmptyOrigin { .. }
            | Self::NoDefaultBranch { .. }
            | Self::OriginNoBranch { .. }
            | Self::AddressUnknown { .. }
            | Self::CommandFailed { .. }
            | Self::TimedOut { .. }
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
            | Self::DockerUnavailable { .. }
            | Self::DockerComposeMissing { .. }
            | Self::DockerNoAddressPool { .. }
            | Self::DockerFailed { .. }
            | Self::DockerForeign { .. }
            | Self::Phase { .. } => None,
        }
    }
}
