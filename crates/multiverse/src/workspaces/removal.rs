//! What a removal of a workspace would delete and lose, as its plan and its
//! result report it.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::backend::HeldCommits;
use crate::record::{Checkout, Workspace};

/// What removing a workspace does, or did, to one of its checkouts.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckoutRemoval {
    /// The checkout.
    pub checkout: Checkout,
    /// What happens to the checkout's directory.
    pub directory: Fate,
    /// What happens to the checkout's branch.
    pub branch: BranchFate,
    /// The commit that the checkout's branch pointed at when the removal
    /// was planned, or `None` when the branch was gone. The removal deletes
    /// the branch only while it still points at this commit.
    pub tip: Option<String>,
    /// The checkout's disposable directories, relative to the checkout,
    /// such as `target/`. The removal deletes them by file descriptor
    /// before it hands the checkout to git or deletes the clone, so no
    /// deadline of git's covers the bulk of the deletion.
    pub disposable: Vec<String>,
    /// The commits that `origin` does not hold, which the removal loses.
    pub lost: Vec<String>,
    /// The commit of each stash entry, which the removal deletes.
    pub stashes: Vec<String>,
}

impl CheckoutRemoval {
    /// Returns the number of commits that the removal loses.
    #[must_use]
    pub fn lost_commits(&self) -> u32 {
        count(&self.lost)
    }

    /// Returns the commit of each stash entry that the removal deletes.
    #[must_use]
    pub fn stashes(&self) -> &[String] {
        &self.stashes
    }
}

/// What removing a workspace does to a checkout's directory or to the
/// workspace's directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The directory is removed.
    Removed,
    /// The directory was already gone.
    Missing,
    /// The directory stays, because it still holds files that mxv did not
    /// write.
    Kept,
}

/// What removing a workspace does to a checkout's branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchFate {
    /// The branch is deleted, because every commit on it is on its base.
    Deleted,
    /// The branch stays, because it holds commits that are not on its base
    /// and the caller did not allow deleting them.
    KeptUnmerged {
        /// The number of commits on the branch that are not on its base, or
        /// `None` when its base names no commit any more, so the number is
        /// unknown.
        commits: Option<u32>,
    },
    /// The branch is deleted with commits that are not on its base,
    /// because the caller allowed it.
    DeletedUnmerged {
        /// The number of commits on the branch that are not on its base, or
        /// `None` when its base names no commit any more.
        commits: Option<u32>,
    },
    /// The branch stays, because it pointed at another commit when the
    /// removal came to delete it than when the removal was planned, so it
    /// may hold work that the plan did not show.
    KeptMoved,
    /// The branch, or its repository, was already gone.
    Missing,
}

/// What the caller allows a removal to lose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allow {
    /// Allows discarding uncommitted changes, untracked files and a clone's
    /// stashes.
    pub discard_changes: bool,
    /// Allows deleting commits that are on no other branch: an unmerged
    /// branch, commits on a detached `HEAD`, or commits of a clone that
    /// `origin` does not hold.
    pub delete_unmerged: bool,
}

/// Reports whether `fresh`, a new plan of the removal that the caller
/// confirmed as `confirmed`, would lose more than `confirmed` showed: a
/// different record, more commits that no branch holds in a checkout, a
/// clone's commit or stash that `confirmed` did not list, or a change to
/// discard that `confirmed` did not list.
pub(super) fn loses_more(fresh: &Removal, confirmed: &Removal) -> bool {
    fresh.workspace != confirmed.workspace
        || fresh
            .checkouts
            .iter()
            .zip(&confirmed.checkouts)
            .any(|(now, seen)| {
                now.lost.iter().any(|commit| !seen.lost.contains(commit))
                    || now
                        .stashes
                        .iter()
                        .any(|stash| !seen.stashes.contains(stash))
            })
        || fresh
            .discarded
            .iter()
            .any(|path| !confirmed.discarded.contains(path))
        || fresh
            .manifest
            .iter()
            .any(|path| !confirmed.manifest.contains(path))
}

/// What removing a workspace does, or did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Removal {
    /// The workspace's record, which is deleted.
    pub workspace: Workspace,
    /// What happens to each checkout, in the record's order.
    pub checkouts: Vec<CheckoutRemoval>,
    /// What happens to the workspace's directory.
    pub directory: Fate,
    /// What the caller allowed the removal to lose.
    pub allow: Allow,
    /// The ignored paths in [`DISPOSABLE`] that the removal deletes, with
    /// the checkout's name in front, such as `app: target/`.
    ///
    /// [`DISPOSABLE`]: crate::DISPOSABLE
    pub disposable: Vec<String>,
    /// The uncommitted changes and untracked paths that the removal discards
    /// because the caller allowed it, in the form of [`RemovalPlan::Dirty`].
    pub discarded: Vec<String>,
    /// The non-disposable gitignored paths of the checkouts.
    pub ignored: Vec<String>,
    /// The paths of `disposable` that only a glob of the repository's own
    /// `mxv.toml` makes disposable, which a caller deletes only after the
    /// person confirms them or allows discarding changes.
    pub manifest: Vec<String>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest, or why its paths
    /// wait for a confirmation.
    pub warnings: Vec<String>,
    /// The workspace manifest, [`Workspace::manifest_file`], which the
    /// removal deletes, or `None` when the workspace has none. A person may
    /// have edited it by hand, so the removal names it.
    pub workspace_manifest: Option<PathBuf>,
}

/// The outcome of [`Workspaces::remove`].
///
/// [`Workspaces::remove`]: crate::Workspaces::remove
#[derive(Debug)]
pub enum RemovalOutcome {
    /// The removal ran, and holds what it did.
    Done(Removal),
    /// The workspace changed after the plan, so a new plan refuses the
    /// removal or would lose more than the plan showed, and nothing was
    /// removed. It holds the new plan. A new plan that is
    /// [`RemovalPlan::Ready`] would lose more commits that no branch holds,
    /// or discard more changes, than the plan that the caller confirmed.
    Changed(RemovalPlan),
}

/// The outcome of [`Workspaces::plan_removal`].
///
/// [`Workspaces::plan_removal`]: crate::Workspaces::plan_removal
#[derive(Debug)]
pub enum RemovalPlan {
    /// Nothing is in the way, and [`Workspaces::remove`] carries out the
    /// removal.
    ///
    /// [`Workspaces::remove`]: crate::Workspaces::remove
    Ready(Removal),
    /// No workspace has the name.
    NotFound,
    /// A checkout has uncommitted or untracked changes, and the caller did
    /// not force the removal.
    Dirty {
        /// The workspace's record.
        workspace: Workspace,
        /// Each change, as `git status --porcelain` prints it, with the
        /// checkout's directory name in front, such as `app: ?? notes.md`.
        changes: Vec<String>,
    },
    /// A clone holds commits that no remote branch of its `origin` holds,
    /// as the clone last fetched them. Deleting the checkout would lose them,
    /// and the caller did not allow deleting unmerged commits.
    Unpushed {
        /// The workspace's record.
        workspace: Workspace,
        /// The checkout's directory.
        checkout: PathBuf,
        /// The number of commits that deleting the checkout would lose.
        commits: u32,
        /// Those commits, by the repository that holds them.
        held: Vec<HeldCommits>,
        /// Each linked worktree made from the clone whose `HEAD` is one of
        /// those commits, by its directory.
        worktrees: Vec<String>,
        /// When the clone's mirror last fetched from origin, which is the
        /// state of origin that the count compares against.
        fetched: Option<SystemTime>,
    },
    /// A clone holds stash entries, and the caller did not allow
    /// discarding changes. Deleting the clone would lose them.
    Stashed {
        /// The workspace's record.
        workspace: Workspace,
        /// The clone's directory.
        checkout: PathBuf,
        /// The number of stash entries.
        stashes: u32,
    },
    /// The workspace's directory or a checkout's directory is a symbolic
    /// link, or a checkout's directory exists but its repository does not
    /// list it as a checkout, so the directory is not the workspace's to
    /// remove (DUR-4).
    Unowned {
        /// The workspace's record.
        workspace: Workspace,
        /// The directory that the record names.
        checkout: PathBuf,
    },
}

/// Returns the number of `items`, which is never more than a `u32` holds in
/// practice, and saturates when it is.
pub(super) fn count(items: &[String]) -> u32 {
    u32::try_from(items.len()).unwrap_or(u32::MAX)
}
