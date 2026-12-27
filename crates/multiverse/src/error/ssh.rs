//! The ssh refusal of a fetch, and the host that it names.

use super::Error;

/// Returns the host of `login`, an [`Error::SshRefused`] login of the form
/// `user@host` or `host`.
pub(super) fn ssh_host(login: &str) -> &str {
    login.rsplit_once('@').map_or(login, |(_, host)| host)
}

impl Error {
    /// Returns the host that ssh refused to connect to, for an
    /// [`Error::SshRefused`], and `None` for every other failure.
    #[must_use]
    pub fn ssh_host(&self) -> Option<&str> {
        match self {
            Self::SshRefused { login, .. } => Some(ssh_host(login)),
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
            | Self::Phase { .. } => None,
        }
    }
}

/// Why ssh refused to connect to the host of an SSH origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshRefusal {
    /// The host accepted none of the keys that ssh offered, such as when
    /// the agent that ssh uses is locked, refused to sign, or holds no key
    /// that the host accepts.
    AuthenticationFailed,
    /// The known hosts file has no key for the host, and ssh would have
    /// asked whether to trust the key that the host showed.
    HostKeyUnverified,
    /// The host showed a key that differs from the one in the known hosts
    /// file.
    HostKeyChanged,
}
