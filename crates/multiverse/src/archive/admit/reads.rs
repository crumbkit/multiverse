//! Reading one checkout for the plan of an archive.
//!
//! The reads change nothing in the checkout, in its repository or in its
//! mirror, so those that do not need each other's answers overlap, and
//! [`Workspaces::admit`] reads several checkouts at the same time. Each plan
//! reads everything afresh. The reads of one plan end at different moments, so
//! a plan alone can miss a change that is made while it reads, such as a commit
//! on a detached `HEAD` once [`Workspaces::kept`] has ended. The snapshot of the
//! checkout after its move therefore reads again each kind of work that a plan
//! keeps, and the archive compares it with a snapshot that it took before the
//! last plan began. A new kind of work that a plan keeps belongs in both.

use super::{
    ArchiveOptions, ArchivePlanned, FileStatus, NotRestored, Uncommitted, Unkeepable, UnkeptKind,
    unusable,
};
use crate::archive::{Archive, ArchiveId, ArchivedCheckout, Archives, UnusableReason};
use crate::backend::{Backend, Changes, Concealed, LargeFile};
use crate::error::Error;
use crate::overlap::both;
use crate::workspaces::{CheckoutRemoval, Fate, Removal, Workspaces};

/// What the plan of an archive needs to know to read each checkout.
pub(super) struct Reading<'a> {
    /// The archives, below whose data the files are compared.
    pub(super) archives: &'a Archives,
    /// What the archive does with the workspace, settled by its options.
    pub(super) removal: &'a Removal,
    /// The archive that an earlier run started and this one resumes.
    pub(super) resuming: Option<&'a Archive>,
    /// The options of the archive.
    pub(super) options: ArchiveOptions,
    /// The id of the archive.
    pub(super) id: &'a ArchiveId,
    /// Whether to list what a restore would not bring back as it was.
    pub(super) refresh: bool,
}

/// What the plan of an archive says about one checkout.
pub(super) struct Read {
    /// The checkout's entry in the record.
    pub(super) archived: ArchivedCheckout,
    /// What was read in the checkout, or `None` for one that an earlier run
    /// retired.
    pub(super) standing: Option<Standing>,
}

/// What the plan of an archive read in a checkout that still stands.
pub(super) struct Standing {
    /// The uncommitted work that the archive keeps.
    pub(super) uncommitted: Uncommitted,
    /// What an archive cannot keep.
    pub(super) unkeepable: Unkeepable,
    /// What a restore would not bring back as it was, when the plan lists it.
    pub(super) not_restored: Option<NotRestored>,
}

impl<B: Backend> Workspaces<B> {
    /// Reads the checkout that `planned` describes. The inner error is the
    /// refusal of a checkout that an archive cannot read. The results are
    /// looked at in one fixed order, so the failure that is returned does not
    /// depend on which read ended first.
    pub(super) fn read_for_plan(
        &self,
        reading: &Reading<'_>,
        planned: &CheckoutRemoval,
    ) -> Result<Result<Read, ArchivePlanned>, Error> {
        let folder = planned.checkout.name.as_str();
        let path = &planned.checkout.path;
        if planned.directory != Fate::Removed {
            let kept = reading
                .resuming
                .and_then(|archive| archive.checkouts.iter().find(|kept| kept.folder == folder));
            return Ok(match kept {
                Some(kept) => Ok(Read {
                    archived: kept.clone(),
                    standing: None,
                }),
                None => Err(unusable(folder, UnusableReason::DirectoryGone)),
            });
        }
        let head = self.backend.head(path)?;
        let Some(commit) = head.commit.clone() else {
            let reason = self.why_no_commit(&planned.checkout, &head);
            return Ok(Err(unusable(folder, reason)));
        };
        let files = || {
            let large = self.backend.large_files(path, reading.options.max_file);
            let lacks = match &large {
                Ok(large) if reading.refresh => {
                    let left_out: Vec<String> =
                        large.iter().map(|file| file.path.clone()).collect();
                    let lacks = self.not_restored(reading.archives, planned, path, &left_out);
                    lacks.map(Some)
                }
                // The caller returns the failure of the large files.
                _ => Ok(None),
            };
            (large, lacks)
        };
        let history = || {
            let (local_only, kept) = both(
                || self.backend.local_only_commits(path, "HEAD"),
                || self.kept(planned, head.branch.as_deref()),
            );
            self.archived(
                planned,
                head.clone(),
                commit.clone(),
                local_only?,
                kept?,
                reading.id,
            )
        };
        let (concealed, ((large, not_restored), archived)) =
            both(|| self.backend.concealed(path), || both(files, history));
        let concealed = concealed?;
        let mut standing = self.scan_checkout(
            reading.removal,
            planned,
            &concealed,
            reading.options.max_file,
            large,
        )?;
        standing.not_restored = not_restored?;
        Ok(Ok(Read {
            archived: archived?,
            standing: Some(standing),
        }))
    }

    /// Scans one standing checkout for uncommitted work and unkeepable items.
    /// Gitignored files are not archived into a tar and are discarded with the
    /// checkout.
    fn scan_checkout(
        &self,
        removal: &Removal,
        planned: &CheckoutRemoval,
        concealed: &Concealed,
        max_file: u64,
        large: Result<Vec<LargeFile>, Error>,
    ) -> Result<Standing, Error> {
        let folder = planned.checkout.name.as_str();
        let path = &planned.checkout.path;
        let mut unkeepable = Unkeepable::default();
        unkeepable.add_concealed(folder, path, concealed);
        let status = Changes {
            changed: of_folder(&removal.discarded, folder)
                .map(str::to_owned)
                .collect(),
            ignored: of_folder(&removal.ignored, folder)
                .chain(of_folder(&removal.disposable, folder))
                .map(str::to_owned)
                .collect(),
            ..Changes::default()
        };
        let (set, _) = self.disposable_set(&removal.workspace, &planned.checkout);
        let repositories = self.untracked_repositories(
            &removal.workspace,
            &planned.checkout,
            &status,
            &set,
            concealed,
        )?;
        unkeepable.add_repositories(folder, path, &repositories);
        let mut left_out = Vec::new();
        for file in large? {
            let status = if file.untracked {
                FileStatus::Untracked
            } else {
                FileStatus::Tracked
            };
            left_out.push(file.path.clone());
            unkeepable.push(
                folder,
                path,
                UnkeptKind::TooLarge {
                    path: file.path,
                    bytes: file.bytes,
                    most: max_file,
                    status,
                },
            );
        }
        let ignored_items: Vec<&str> = of_folder(&removal.ignored, folder).collect();
        let nested: Vec<String> = concealed
            .nested
            .iter()
            .map(|item| format!("?? {item}"))
            .collect();
        let uncommitted = Uncommitted {
            folder: folder.to_owned(),
            changes: of_folder(&removal.discarded, folder)
                .filter(|item| {
                    !ignored_items.contains(item)
                        && !nested.iter().any(|n| n == item)
                        && !left_out
                            .iter()
                            .any(|large| item.get(3..) == Some(large.as_str()))
                })
                .map(str::to_owned)
                .collect(),
            left_out,
        };
        Ok(Standing {
            uncommitted,
            unkeepable,
            not_restored: None,
        })
    }
}

/// Returns the items of `listed`, each `<folder>: <item>`, whose folder is
/// `folder`, without the folder.
fn of_folder<'a>(listed: &'a [String], folder: &'a str) -> impl Iterator<Item = &'a str> {
    listed.iter().filter_map(move |item| {
        item.strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix(": "))
    })
}
