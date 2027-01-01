//! Reading one checkout for the plan of an archive.
//!
//! The reads change nothing in the checkout, in its repository or in its
//! mirror, so those that do not need each other's answers overlap, and
//! [`Workspaces::admit`] reads several checkouts at the same time. Each plan
//! reads everything afresh.

use super::{
    ArchiveOptions, ArchivePlanned, FileStatus, NotRestored, Uncommitted, Unkeepable, UnkeptKind,
    unusable,
};
use crate::archive::{ArchiveId, ArchivedCheckout, Archives, UnusableReason};
use crate::backend::{Backend, Files, HeldBy, HeldCommits, LargeFile, Operation};
use crate::error::Error;
use crate::overlap::both;
use crate::workspaces::{CheckoutRemoval, Fate, Removal, Workspaces};

/// What the plan of an archive needs to know to read each checkout.
pub(super) struct Reading<'a> {
    /// The archives, below whose data the files are compared.
    pub(super) archives: &'a Archives,
    /// What the archive does with the workspace, settled by its options.
    pub(super) removal: &'a Removal,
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
            return Ok(Err(unusable(folder, UnusableReason::DirectoryGone)));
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
        let submodule_work = || {
            both(
                || self.backend.held_commits(path),
                || self.backend.submodule_stashes(path),
            )
        };
        let (((paused, nested), (held, sub_stashes)), ((large, not_restored), archived)) = both(
            || {
                both(
                    || {
                        both(
                            || self.backend.paused_operations(path),
                            || self.backend.nested_repositories(path),
                        )
                    },
                    submodule_work,
                )
            },
            || both(files, history),
        );
        let (paused, nested) = (paused?, nested?);
        let (held, sub_stashes) = (held?, sub_stashes?);
        let mut standing = self.scan_checkout(
            reading.removal,
            planned,
            &paused,
            &nested,
            &held,
            &sub_stashes,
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
    #[expect(
        clippy::too_many_arguments,
        reason = "each checkout scan input comes from a parallel read"
    )]
    fn scan_checkout(
        &self,
        removal: &Removal,
        planned: &CheckoutRemoval,
        paused: &[Operation],
        nested_repos: &[String],
        held: &[HeldCommits],
        sub_stashes: &[(String, Files, std::path::PathBuf, Vec<String>)],
        max_file: u64,
        large: Result<Vec<LargeFile>, Error>,
    ) -> Result<Standing, Error> {
        let folder = planned.checkout.name.as_str();
        let path = &planned.checkout.path;
        let mut unkeepable = Unkeepable::default();
        for nested in nested_repos {
            unkeepable.push(
                folder,
                path,
                UnkeptKind::Nested {
                    path: nested.clone(),
                },
            );
        }
        for operation in paused {
            unkeepable.push(
                folder,
                path,
                UnkeptKind::Paused {
                    operation: *operation,
                },
            );
        }
        for sub in held.iter().filter(|h| h.by == HeldBy::Submodule) {
            let count = sub.commits.len();
            let work = if count == 1 {
                "1 unpushed commit".to_owned()
            } else {
                format!("{count} unpushed commits")
            };
            unkeepable.push(
                folder,
                path,
                UnkeptKind::Submodule {
                    path: sub.path.clone(),
                    work,
                    files: sub.files,
                    dir: sub.dir.clone(),
                },
            );
        }
        for (sub_path, files, dir, stashes) in sub_stashes {
            let count = stashes.len();
            let work = if count == 1 {
                "1 stash entry".to_owned()
            } else {
                format!("{count} stash entries")
            };
            unkeepable.push(
                folder,
                path,
                UnkeptKind::Submodule {
                    path: sub_path.clone(),
                    work,
                    files: *files,
                    dir: dir.clone(),
                },
            );
        }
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
        let nested: Vec<String> = nested_repos
            .iter()
            .map(|item| format!("?? {item}"))
            .collect();
        let uncommitted = Uncommitted {
            folder: folder.to_owned(),
            changes: of_folder(&removal.discarded, folder)
                .filter(|item| {
                    !nested.iter().any(|n| n == item)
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
