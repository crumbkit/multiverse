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

use super::{ArchiveOptions, ArchivePlanned, NotRestored, Uncommitted, Unkeepable, unusable};
use crate::archive::ignored::IgnoredSource;
use crate::archive::{Archive, ArchiveId, ArchivedCheckout, Archives, UnusableReason};
use crate::backend::{Backend, Concealed, Unread};
use crate::error::Error;
use crate::overlap::both;
use crate::record::WorkspaceKind;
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
    /// The ignored files that the archive keeps.
    pub(super) ignored: Vec<IgnoredSource>,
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
        if planned.partial_worktree() {
            return Ok(Err(unusable(folder, UnusableReason::RemovalStopped)));
        }
        let head = self.backend.head(path)?;
        let Some(commit) = head.commit.clone() else {
            let reason = self.why_no_commit(&planned.checkout, &head);
            return Ok(Err(unusable(folder, reason)));
        };
        let kind = reading.removal.workspace.kind;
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
                || self.backend.local_only_commits(path, "HEAD", &self.host),
                || self.kept(kind, planned, head.branch.as_deref()),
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
        let (concealed, ((large, not_restored), archived)) = both(
            || self.backend.concealed(path, &self.host),
            || both(files, history),
        );
        let concealed = concealed?;
        if kind == WorkspaceKind::Worktree
            && let Some(reason) = submodule_reason(&concealed)
        {
            return Ok(Err(unusable(folder, reason)));
        }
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
}

/// Returns why a worktree with a submodule of `found` cannot be archived, or
/// `None` when it has none.
fn submodule_reason(found: &Concealed) -> Option<UnusableReason> {
    // One whose changes mxv does not read comes first, because its stash entries
    // are in `submodules` too.
    let mut hidden = found.unread.iter().filter(|one| one.hides_changes());
    if let Some(path) = hidden.find_map(Unread::submodule_path) {
        return Some(UnusableReason::UnreadSubmodule(path.clone()));
    }
    let read = found.submodules.iter().map(|work| &work.path);
    let mut all = read.chain(found.unread.iter().filter_map(Unread::submodule_path));
    all.next().cloned().map(UnusableReason::Submodule)
}
