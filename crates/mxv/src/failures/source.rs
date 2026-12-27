//! The library error behind each [`MxvFailure`]: how one becomes a failure,
//! and which one a failure names as its source.

use multiverse::{Error, RepoUrlError};

use super::MxvFailure;

impl From<RepoUrlError> for MxvFailure {
    /// Reads a refused `--repo` value as [`MxvFailure::OriginRefused`].
    fn from(refusal: RepoUrlError) -> Self {
        Self::OriginRefused { refusal }
    }
}

impl From<Error> for MxvFailure {
    fn from(error: Error) -> Self {
        match error {
            // A write found the record gone, because another command
            // archived or removed the workspace after this one read it.
            Error::RecordMissing { name } => Self::NotFound {
                name: name.to_string(),
            },
            Error::RepositoryNotFound { .. }
            | Error::NoOrigin { .. }
            | Error::OriginRefused { .. }
            | Error::EmptyOrigin { .. }
            | Error::NoDefaultBranch { .. }
            | Error::OriginNoBranch { .. }
            | Error::AddressUnknown { .. }
            | Error::ProgramMissing { .. }
            | Error::CommandFailed { .. }
            | Error::TimedOut { .. }
            | Error::StateUnreadable { .. }
            | Error::Unwritable { .. }
            | Error::CorruptRecord { .. }
            | Error::Inaccessible { .. }
            | Error::MismatchedRecord { .. }
            | Error::StateChanged { .. }
            | Error::TransitionRefused { .. }
            | Error::MismatchedCheckout { .. }
            | Error::WrongLock { .. }
            | Error::HostMismatch { .. }
            | Error::OtherHost { .. }
            | Error::HostDataTooLarge { .. }
            | Error::HostHookFailed { .. }
            | Error::HostFileUnkeepable { .. }
            | Error::HostFilesTooMany { .. }
            | Error::HostFileTooLarge { .. }
            | Error::HostFilesTooLarge { .. }
            | Error::ArchiveUnfinished { .. }
            | Error::NewerRecord { .. }
            | Error::ProcessUnstartable { .. }
            | Error::ProcessTable { .. }
            | Error::UnsupportedOs { .. }
            | Error::Busy { .. }
            | Error::GrantsBusy { .. }
            | Error::DatedNamesTaken { .. }
            | Error::StoppedRestoreHoldsOtherFiles { .. }
            | Error::MirrorBusy { .. }
            | Error::MirrorFetchFailed { .. }
            | Error::SshRefused { .. }
            | Error::TemplateInvalid { .. }
            | Error::TemplateAmbiguous { .. }
            | Error::ManifestUntrusted { .. }
            | Error::NoFreePort { .. }
            | Error::DockerMissing { .. }
            | Error::DockerComposeMissing { .. }
            | Error::DockerNoAddressPool { .. }
            | Error::DockerUnavailable { .. }
            | Error::DockerFailed { .. }
            | Error::DockerForeign { .. }
            | Error::KeychainRefused { .. }
            | Error::Phase { .. } => Self::Library(error),
            _ => Self::Library(error),
        }
    }
}

impl std::error::Error for MxvFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BadName { reason, .. } => Some(reason),
            Self::Library(error) => error.source(),
            Self::ConfigUnreadable { source, .. } => Some(source),
            Self::NotFound { .. }
            | Self::Replaced { .. }
            | Self::Creating { .. }
            | Self::Exists { .. }
            | Self::Dirty { .. }
            | Self::DirectoryTaken { .. }
            | Self::Unowned { .. }
            | Self::BranchExists { .. }
            | Self::FolderTaken { .. }
            | Self::BadFolder { .. }
            | Self::OriginRefused { .. }
            | Self::CheckoutNotFound { .. }
            | Self::Worktrees { .. }
            | Self::ManifestNeeded { .. }
            | Self::Incomplete { .. }
            | Self::ExistingFolderInvalid { .. }
            | Self::ResumeBlocked { .. }
            | Self::IgnoredFiles { .. }
            | Self::ManifestDisposable { .. }
            | Self::Changed { .. }
            | Self::RemoveInUse { .. }
            | Self::RepairChanged { .. }
            | Self::RestoreChanged { .. }
            | Self::StrayCommits { .. }
            | Self::Unpushed { .. }
            | Self::Stashed { .. }
            | Self::Locked { .. }
            | Self::NoHome
            | Self::RelativeRoot { .. }
            | Self::NoLimit { .. }
            | Self::PartlyCleaned { .. }
            | Self::BadConfig { .. } => None,
        }
    }
}
