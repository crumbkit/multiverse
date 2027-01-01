//! The failure that a refused restore gets.

use multiverse::RestoreRefusal;

use super::super::{ArchiveFailure, Occupant};
use super::Asked;
use crate::failures::MxvFailure;

impl Asked<'_> {
    /// Returns the failure of a restore whose records changed after its
    /// question.
    pub(crate) fn restore_changed(&self) -> crumbkit::Error {
        MxvFailure::RestoreChanged {
            name: self.name.to_string(),
            given: self.given,
        }
        .into()
    }

    /// Returns the failure of a restore that `error` ends.
    pub(crate) fn restore_error(&self, error: multiverse::Error) -> crumbkit::Error {
        if let multiverse::Error::RepositoryNotFound { path } = error {
            return ArchiveFailure::RepositoryGone {
                name: self.name.to_string(),
                path,
                given: self.given,
            }
            .into();
        }
        MxvFailure::from(error).into()
    }

    /// Returns the failure of a restore that ends with `refusal`.
    pub(crate) fn restore_refusal(&self, refusal: RestoreRefusal) -> ArchiveFailure {
        let name = self.name.to_string();
        let given = self.given;
        match refusal {
            RestoreRefusal::MirrorMissing { checkouts } => ArchiveFailure::RestoreMirrorMissing {
                name,
                checkouts,
                given,
            },
            RestoreRefusal::Unfinished(_) => ArchiveFailure::RestoreUnfinished {
                name,
                finisher: self.finisher(),
                lost: self.lost(),
            },
            RestoreRefusal::NameTaken { path, record } => ArchiveFailure::RestoreNameTaken {
                name,
                path: path.display().to_string(),
                given,
                occupant: if record {
                    self.occupant()
                } else {
                    Occupant::Directory
                },
            },
            RestoreRefusal::CommitMissing { folder, commit } => ArchiveFailure::CommitMissing {
                name,
                holder: self.pin_holder(&folder),
                folder,
                commit,
                given,
            },
            RestoreRefusal::OriginRefused { folder, refusal } => ArchiveFailure::OriginRefused {
                name,
                folder,
                refusal,
                record: self
                    .environment
                    .archives()
                    .unwrap_or_default()
                    .join(self.name.as_str())
                    .join("archive.json"),
                given,
            },
            RestoreRefusal::LegacyFiles { paths } => {
                ArchiveFailure::RestoreLegacyFiles { name, paths, given }
            }
            RestoreRefusal::NotFound => ArchiveFailure::RestoreNotFound { name },
            _ => ArchiveFailure::RestoreNotFound { name },
        }
    }
}
