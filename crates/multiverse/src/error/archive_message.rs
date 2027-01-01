//! The sentences about a template or a `--manifest` file that mxv cannot use.

use std::fmt;

use super::Error;
use crate::printable::{in_quotes, path_in_quotes, printable};

impl Error {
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
            | Self::WrongLock { .. }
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
            | Self::NoFreePort { .. }
            | Self::Phase { .. } => Ok(()),
        }
    }
}
