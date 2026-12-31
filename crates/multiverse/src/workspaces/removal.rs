//! What a removal of a workspace would delete and lose, as its plan and its
//! result report it.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::backend::{Files, HeldBy, HeldCommits, Unread};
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
    /// What only a worktree or only a clone has.
    pub kind: RemovalKind,
    /// The commits among [`CheckoutRemoval::lost_commits`] that a submodule or
    /// a repository which git does not track holds, one entry for each, but for
    /// those of a submodule whose git directory a clone keeps.
    pub apart: Vec<ApartCommits>,
    /// Each part of the checkout that mxv cannot read, so it cannot tell which
    /// commits of it the removal deletes.
    pub unread: Vec<Unread>,
}

/// The commits of a repository inside a checkout that a removal loses.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApartCommits {
    /// Whether it is a submodule or a repository that git does not track.
    pub by: HeldBy,
    /// Its path, relative to the checkout, or the name of a submodule whose
    /// files are gone.
    pub path: String,
    /// What its folder holds.
    pub files: Files,
    /// The number of its commits that no remote of it holds.
    pub commits: u32,
}

impl CheckoutRemoval {
    /// Returns the number of commits that the removal loses: for a
    /// worktree, those that its `HEAD` holds and no branch holds, and for a
    /// clone, those that `origin` does not hold, both with those of
    /// `apart`.
    #[must_use]
    pub fn lost_commits(&self) -> u32 {
        match &self.kind {
            RemovalKind::Worktree { stray_commits, .. } => *stray_commits,
            RemovalKind::Clone { lost, .. } => count(lost),
        }
    }

    /// Returns the commit of each stash entry that the removal deletes: a
    /// clone's stashes, and none for a worktree, whose stashes stay in its
    /// repository.
    #[must_use]
    pub fn stashes(&self) -> &[String] {
        match &self.kind {
            RemovalKind::Clone { stashes, .. } => stashes,
            RemovalKind::Worktree { .. } => &[],
        }
    }

    /// Reports whether the checkout is a worktree whose `.git` file is
    /// gone, as the worktree's `partial` says. A clone never is.
    #[must_use]
    pub const fn partial_worktree(&self) -> bool {
        matches!(self.kind, RemovalKind::Worktree { partial: true, .. })
    }
}

/// What removing a checkout does that depends on how the checkout was
/// made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemovalKind {
    /// A worktree of the person's repository.
    Worktree {
        /// The number of commits that the checkout's `HEAD` holds and no
        /// branch holds, such as commits on a detached `HEAD`, and of those of
        /// [`CheckoutRemoval::apart`], which the removal loses.
        stray_commits: u32,
        /// Whether the removal unlocks the checkout first, because a
        /// killed `git worktree add` left it locked with the reason
        /// [`INITIALIZING`].
        ///
        /// [`INITIALIZING`]: crate::backend::INITIALIZING
        unlock: bool,
        /// Whether the checkout's `.git` file is gone, because an earlier
        /// removal stopped partway. Git can no longer read it, so the
        /// removal deletes what is left by file descriptor and then prunes
        /// the repository's entry, and only when the caller allowed
        /// discarding changes.
        partial: bool,
    },
    /// A clone of its own, whose branch and commits live only in its
    /// `.git`.
    Clone {
        /// The commits that `origin` does not hold and those of
        /// [`CheckoutRemoval::apart`], which the removal loses.
        lost: Vec<String>,
        /// The commit of each stash entry, which the removal deletes.
        stashes: Vec<String>,
    },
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

/// What the caller allows a removal to lose. Each permission is separate,
/// so discarding changes never deletes commits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allow {
    /// Allows discarding uncommitted changes, untracked files and ignored
    /// files outside [`DISPOSABLE`], as `mxv remove --force` does.
    ///
    /// [`DISPOSABLE`]: crate::DISPOSABLE
    pub discard_changes: bool,
    /// Allows deleting commits that are on no other branch: an unmerged
    /// branch, commits on a detached `HEAD`, the commits of a clone that
    /// `origin` does not hold, such commits in the submodules of a clone or of a
    /// worktree, and commits of a repository that git does not track in one
    /// which no remote of it holds, as `mxv remove --delete-unmerged` does.
    pub delete_unmerged: bool,
}

/// Reports whether `fresh`, a new plan of the removal that the caller
/// confirmed as `confirmed`, would lose more than `confirmed` showed: a
/// different record, more commits that no branch holds in a checkout, a
/// clone's commit or stash that `confirmed` did not list, a part of a checkout
/// that mxv could read then, or a change or ignored path to discard that
/// `confirmed` did not list.
pub(super) fn loses_more(fresh: &Removal, confirmed: &Removal) -> bool {
    fresh.workspace != confirmed.workspace
        || fresh
            .checkouts
            .iter()
            .zip(&confirmed.checkouts)
            .any(|(now, seen)| {
                now.unread
                    .iter()
                    .any(|unread| !seen.unread.contains(unread))
            })
        || fresh
            .checkouts
            .iter()
            .zip(&confirmed.checkouts)
            .any(|(now, seen)| match (&now.kind, &seen.kind) {
                (
                    RemovalKind::Clone { lost, stashes },
                    RemovalKind::Clone {
                        lost: seen_lost,
                        stashes: seen_stashes,
                    },
                ) => {
                    lost.iter().any(|commit| !seen_lost.contains(commit))
                        || stashes.iter().any(|stash| !seen_stashes.contains(stash))
                }
                (RemovalKind::Worktree { .. }, RemovalKind::Worktree { .. }) => {
                    now.lost_commits() > seen.lost_commits()
                }
                // A checkout made another way is another checkout.
                (RemovalKind::Clone { .. } | RemovalKind::Worktree { .. }, _) => true,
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
    /// The changes and other ignored paths that the removal discards
    /// because the caller allowed it, in the form of
    /// [`RemovalPlan::Dirty`] and [`RemovalPlan::IgnoredFiles`].
    pub discarded: Vec<String>,
    /// The paths of `discarded` that git ignores, in the form of
    /// [`RemovalPlan::IgnoredFiles`], which `mxv archive` refuses to keep.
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
        /// Whether one of them is a submodule whose changes mxv does not read.
        uncounted_submodule: bool,
    },
    /// A checkout holds ignored files outside [`DISPOSABLE`], such as
    /// `.env`, and the caller did not allow discarding changes.
    ///
    /// [`DISPOSABLE`]: crate::DISPOSABLE
    IgnoredFiles {
        /// The workspace's record.
        workspace: Workspace,
        /// Each ignored path, with the checkout's name in front, such as
        /// `app: .env`.
        paths: Vec<String>,
        /// Why a checkout's disposable set holds fewer globs than its
        /// `mxv.toml` declares, such as an invalid manifest.
        warnings: Vec<String>,
    },
    /// A checkout's `HEAD` holds commits that no branch holds, such as
    /// commits on a detached `HEAD`, and the caller did not allow deleting
    /// unmerged commits.
    StrayCommits {
        /// The workspace's record.
        workspace: Workspace,
        /// The checkout's directory.
        checkout: PathBuf,
        /// The number of commits that removing the checkout would lose.
        commits: u32,
    },
    /// A clone holds commits that no remote branch of its `origin` holds,
    /// as the clone last fetched them, a submodule of a clone or a worktree
    /// does, or a repository in one that git does not track holds commits that
    /// no remote of it holds. Deleting the checkout would lose them, and the
    /// caller did not allow deleting unmerged commits. The same holds when mxv
    /// cannot tell which commits a part of the checkout holds.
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
        /// Each part of the checkout that mxv cannot read, whose commits are
        /// then not counted.
        unread: Vec<Unread>,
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
    /// A checkout is locked for a reason other than
    /// [`INITIALIZING`], so something else may
    /// still use it, such as a checkout on a removable disk.
    ///
    /// [`INITIALIZING`]: crate::backend::INITIALIZING
    Locked {
        /// The workspace's record.
        workspace: Workspace,
        /// The checkout's directory.
        checkout: PathBuf,
        /// The lock's reason, which is empty when the lock gives none.
        reason: String,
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
