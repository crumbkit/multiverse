//! What a restore put back, as `mxv restore` prints it.

use multiverse::{Archive, ArchivedCheckout, IgnoredEntry, KEPT_NAMESPACE, PutBack};
use schemars::JsonSchema;
use serde::Serialize;

use crate::rows::LifecycleState;

/// One port that a restore could not keep.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PortRow {
    /// The port's name in the manifest.
    pub(super) name: String,
    /// The port that the workspace held.
    pub(super) from: u16,
    /// The port that it holds now.
    pub(super) to: u16,
}

/// One checkout that a restore rebuilt.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RestoredCheckout {
    /// The checkout's folder.
    pub(super) folder: String,
    /// The checkout's directory.
    pub(super) path: String,
    /// The checkout's branch, or null for a detached `HEAD`.
    pub(super) branch: Option<String>,
    /// The commit that the checkout is at.
    pub(super) commit: String,
}

/// One thing that only a lost mirror held, which a restore from origin could
/// not put back.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct LostPinRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// What was lost.
    pub(super) what: String,
}

/// What a restore put back into one checkout besides its commit.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PutBackRow {
    /// The checkout's folder.
    pub(super) folder: String,
    /// The checkout's directory.
    pub(super) path: String,
    /// Whether the restore put back uncommitted work.
    pub(super) uncommitted: bool,
    /// The number of files with staged changes, which a dry run does not
    /// count.
    pub(super) staged: usize,
    /// The number of files with unstaged changes, which a dry run does not
    /// count.
    pub(super) unstaged: usize,
    /// The number of untracked paths, which a dry run does not count.
    pub(super) untracked: usize,
    /// The number of stash entries.
    pub(super) stashes: usize,
    /// Each local branch besides the checkout's own.
    pub(super) branches: Vec<String>,
    /// Each tag that origin does not hold.
    pub(super) tags: Vec<String>,
    /// Each per-worktree reference, by its name below `refs/worktree/`.
    pub(super) worktree: Vec<String>,
    /// Each reference below `refs/mxv/kept/` that keeps a commit no branch
    /// reaches.
    pub(super) kept: Vec<String>,
    /// Each submodule that comes back uninitialised, which a dry run does
    /// not list.
    pub(super) submodules: Vec<String>,
    /// Each ignored file or link that the restore wrote back from the
    /// archive's private tar, relative to the workspace's directory, such
    /// as `app/.env`.
    pub(super) ignored: Vec<String>,
}

impl PutBackRow {
    /// Returns the row of what a restore put back, `put_back`, into the
    /// checkout at `path`, which held uncommitted work when `uncommitted`.
    pub(super) fn restored(put_back: PutBack, path: String, uncommitted: bool) -> Self {
        Self {
            folder: put_back.folder,
            path,
            uncommitted,
            staged: put_back.staged,
            unstaged: put_back.unstaged,
            untracked: put_back.untracked,
            stashes: put_back.stashes,
            branches: put_back.branches,
            tags: put_back.tags,
            worktree: put_back.worktree,
            kept: put_back.kept,
            submodules: put_back.submodules,
            ignored: put_back.ignored,
        }
    }

    /// Returns the row of what a restore of `checkout` would put back,
    /// with the entries of `ignored` that belong to it.
    pub(super) fn planned(checkout: &ArchivedCheckout, ignored: &[IgnoredEntry]) -> Self {
        let kept = &checkout.kept;
        Self {
            folder: checkout.folder.clone(),
            path: checkout.path.display().to_string(),
            uncommitted: kept.wip.is_some(),
            staged: 0,
            unstaged: 0,
            untracked: 0,
            stashes: kept.stashes.len(),
            branches: kept.branches.keys().cloned().collect(),
            tags: kept.tags.keys().cloned().collect(),
            worktree: kept.worktree.keys().cloned().collect(),
            kept: kept
                .orphans
                .iter()
                .map(|commit| format!("{KEPT_NAMESPACE}{commit}"))
                .collect(),
            submodules: Vec::new(),
            ignored: ignored
                .iter()
                .filter(|entry| entry.folder() == checkout.folder)
                .map(|entry| entry.path.clone())
                .collect(),
        }
    }

    /// Reports whether the row says nothing.
    pub(super) fn is_empty(&self) -> bool {
        !self.uncommitted
            && self.stashes == 0
            && self.branches.is_empty()
            && self.tags.is_empty()
            && self.worktree.is_empty()
            && self.kept.is_empty()
            && self.submodules.is_empty()
            && self.ignored.is_empty()
    }
}

/// What `mxv restore` did, or would do on a dry run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RestoreResult {
    /// Whether the run restored the workspace, would restore it on a dry
    /// run, or had nothing to do because a workspace already holds the
    /// name and no archive needs restoring.
    pub(super) state: LifecycleState,
    /// The workspace's name.
    pub(super) name: String,
    /// The workspace's directory.
    pub(super) path: String,
    /// The workspace's directory when a restore that stopped had left it
    /// and the run first deleted it with everything in it, or would on a dry
    /// run, or null.
    pub(super) directory_deleted: Option<String>,
    /// The pins of the archive record that an earlier restore rebuilt and
    /// stopped before it deleted, which an unchanged run deleted with the
    /// record, or would delete on a dry run. Empty otherwise.
    pub(super) stale_pins: Vec<String>,
    /// Whether an unchanged run found such an archive record, which may
    /// have no pins.
    #[serde(skip)]
    pub(super) stale: bool,
    /// The checkouts that the restore rebuilt.
    pub(super) checkouts: Vec<RestoredCheckout>,
    /// What the restore put back into each checkout besides its commit, or
    /// would put back, for each checkout that has something.
    pub(super) put_back: Vec<PutBackRow>,
    /// Each ignored file or link that `--force` left out, because the
    /// archive's copy of it is missing or differs from its digest, relative
    /// to the workspace's directory. A dry run does not read the copies, so
    /// it lists none.
    pub(super) lost: Vec<String>,
    /// Each pin of a lost mirror that origin did not hold, so the restore
    /// could not put it back.
    pub(super) lost_pins: Vec<LostPinRow>,
    /// Each port that the restore gave a new number.
    pub(super) ports: Vec<PortRow>,
    /// The folder of each clone whose mirror mxv clones again from its
    /// origin.
    pub(super) missing_mirrors: Vec<String>,
    /// What the run could not finish, one sentence for each.
    pub(super) warnings: Vec<String>,
    /// Whether the result reports a dry run, which changed nothing.
    #[serde(skip)]
    pub(super) planned: bool,
}

/// Returns the checkouts of `archive` as the rows of a restore.
pub(super) fn restored_checkouts(archive: &Archive) -> Vec<RestoredCheckout> {
    archive
        .checkouts
        .iter()
        .map(|checkout| RestoredCheckout {
            folder: checkout.folder.clone(),
            path: checkout.path.display().to_string(),
            branch: (!checkout.detached).then(|| checkout.branch.clone()),
            commit: checkout.commit.clone(),
        })
        .collect()
}

/// Returns `changes` as rows.
pub(super) fn port_rows(changes: Vec<multiverse::PortChange>) -> Vec<PortRow> {
    changes
        .into_iter()
        .map(|change| PortRow {
            name: change.name,
            from: change.from,
            to: change.to,
        })
        .collect()
}
