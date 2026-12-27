//! The sentences about an archive that a repair, a restore or a removal
//! found in its way, about a template or a `--manifest` file that mxv cannot
//! use, and about a host's data and files.

use std::fmt;

use super::Error;
use crate::printable::{in_quotes, path_in_quotes, printable};

impl Error {
    /// Writes the text of a repair, a restore or a removal of an archive
    /// that found something in its way and changed nothing.
    pub(super) fn fmt_repair(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DatedNamesTaken { name, last } => write!(
                formatter,
                "every dated name for the older archive of {name}, up to {last}, is already taken"
            ),
            Self::StoppedRestoreHoldsOtherFiles { name, path, found } => write!(
                formatter,
                "a stopped restore of {name} made the directory {}, {found}",
                path_in_quotes(path)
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
            | Self::Phase { .. } => Ok(()),
        }
    }

    /// Writes the text of a template or a `--manifest` file that mxv
    /// cannot use.
    pub(super) fn fmt_template(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TemplateInvalid { path, message } => write!(
                formatter,
                "the template {} cannot be used: {}",
                path_in_quotes(path),
                printable(message)
            ),
            Self::ManifestUntrusted { path, reason } => write!(
                formatter,
                "mxv does not copy {} as a workspace manifest, because {}, where a repository or an agent could have written it",
                path_in_quotes(path),
                printable(reason)
            ),
            Self::TemplateAmbiguous { origin, templates } => write!(
                formatter,
                "more than one template lists the origin {}: {}",
                in_quotes(&origin.to_string()),
                templates
                    .iter()
                    .map(|path| path_in_quotes(path))
                    .collect::<Vec<_>>()
                    .join(", ")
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
            | Self::NoFreePort { .. }
            | Self::DockerMissing { .. }
            | Self::DockerComposeMissing { .. }
            | Self::DockerNoAddressPool { .. }
            | Self::DockerUnavailable { .. }
            | Self::DockerFailed { .. }
            | Self::DockerForeign { .. }
            | Self::Phase { .. } => Ok(()),
        }
    }
}

impl Error {
    /// Writes the text of a failure that concerns a host's data or files.
    pub(super) fn fmt_host(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what_to_do = "so the archive stopped before it moved any checkout; the host keeps fewer files, such as one archive file that it makes itself, and archives again";
        match self {
            Self::OtherHost { workspace, owner } => write!(
                formatter,
                "the workspace {workspace} belongs to the host {owner}, so only {owner} changes it and nothing was written"
            ),
            Self::HostDataTooLarge {
                name,
                values,
                bytes,
            } => write!(
                formatter,
                "the host data of the workspace {name} holds {values} values in {bytes} bytes, and a record keeps at most {} values in {} bytes, so nothing was written; keep fewer values and put bulk data in the host's files",
                crate::record::MOST_HOST_VALUES,
                crate::record::MOST_HOST_DATA_BYTES,
            ),
            Self::HostHookFailed { name, message } => write!(
                formatter,
                "the host's archive hook failed to save the files of the workspace {name}, so the archive stopped before it moved any checkout: {message}",
                message = in_quotes(&message)
            ),
            Self::HostFileUnkeepable { name, path } => write!(
                formatter,
                "the host's archive hook wrote {path} for the workspace {name}, which is not a regular file or directory, {what_to_do}",
                path = in_quotes(&path)
            ),
            Self::HostFilesTooMany { name, count } => write!(
                formatter,
                "the host's archive hook wrote at least {count} files for the workspace {name}, more than the {} an archive keeps, {what_to_do}",
                crate::archive::MOST_HOST_FILES
            ),
            Self::HostFileTooLarge { name, path, bytes } => write!(
                formatter,
                "the host's archive hook wrote {path} of {bytes} bytes for the workspace {name}, more than the {} bytes an archive keeps of one file, {what_to_do}",
                crate::archive::ARCHIVE_MAX_FILE,
                path = in_quotes(&path)
            ),
            Self::HostFilesTooLarge { name, bytes } => write!(
                formatter,
                "the host's archive hook wrote at least {bytes} bytes for the workspace {name}, more than the {} bytes an archive keeps of a host's files, {what_to_do}",
                crate::archive::MOST_HOST_FILE_BYTES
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
            | Self::Phase { .. } => Ok(()),
        }
    }
}
