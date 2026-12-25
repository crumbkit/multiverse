//! The failure that a refused restore gets.

use std::path::PathBuf;

use multiverse::RestoreRefusal;

use super::super::{ArchiveFailure, Occupant, PinHolder};
use super::Asked;
use crate::archive::archives;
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

    /// Returns the failure of a restore that `error` ends. The archive names
    /// the repository of a worktree, so the caller cannot give another.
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
            RestoreRefusal::BranchMoved {
                folder,
                branch,
                pinned,
                tip,
            } => ArchiveFailure::BranchMoved {
                name,
                repository: match self.pin_holder(&folder) {
                    PinHolder::Repository(dir) | PinHolder::Mirror(dir) => dir,
                },
                folder,
                branch,
                pinned,
                tip,
                given,
            },
            RestoreRefusal::CommitMissing { folder, commit } => ArchiveFailure::CommitMissing {
                name,
                holder: self.pin_holder(&folder),
                folder,
                commit,
                given,
            },
            RestoreRefusal::RootFileChanged { path } => ArchiveFailure::RootFileChanged {
                name,
                copy: self.copy_of(&path),
                path,
                given,
            },
            RestoreRefusal::IgnoredDamaged { paths } => ArchiveFailure::IgnoredDamaged {
                name,
                paths,
                given,
                tar: self.tar(),
            },
            RestoreRefusal::IgnoredTaken { paths } => {
                ArchiveFailure::IgnoredTaken { name, paths, given }
            }
            RestoreRefusal::HostHookMissing { owner } => ArchiveFailure::HostHookMissing {
                name,
                owner: owner.map_or_else(|| "unknown".to_owned(), |owner| owner.to_string()),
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
            RestoreRefusal::NotFound
            | RestoreRefusal::HostFilesDamaged { .. }
            | RestoreRefusal::HostCheckFailed { .. } => ArchiveFailure::RestoreNotFound { name },
            _ => ArchiveFailure::RestoreNotFound { name },
        }
    }

    /// Returns the archive's tar of the ignored files.
    fn tar(&self) -> PathBuf {
        archives(self.environment)
            .ok()
            .zip(self.archived())
            .map(|(archives, archive)| archives.tar_of(&archive))
            .unwrap_or_default()
    }

    /// Returns the archive's copy of the file `path`.
    fn copy_of(&self, path: &str) -> PathBuf {
        archives(self.environment)
            .ok()
            .zip(self.archived())
            .map_or_else(
                || PathBuf::from(path),
                |(archives, archive)| archives.copy_of(&archive, path),
            )
    }
}
