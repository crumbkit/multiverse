//! The result of `mxv remove`.

use multiverse::{BranchFate, CheckoutRemoval, Fate, HeldBy, RemovalKind, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use super::archived::DeletedBranchRow;

/// Whether a run of `mxv archive`, `mxv restore` or `mxv remove` changed
/// anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LifecycleState {
    /// The run did what the result reports.
    Done,
    /// A dry run: the run would do what the result reports.
    Planned,
    /// The verb's goal already held, so there was nothing to do and the
    /// run changed nothing, except to delete an archive record that an
    /// earlier restore left behind.
    Unchanged,
}

impl LifecycleState {
    /// Returns `Planned` for a dry run, or else `Done`.
    pub(crate) const fn of(planned: bool) -> Self {
        if planned { Self::Planned } else { Self::Done }
    }
}

/// What `mxv remove` did to a workspace, or would do on a dry run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RemovalResult {
    /// Whether the run removed something, would remove it on a dry run, or
    /// had nothing to do because no workspace, or with `--archived` no
    /// archive, has the name.
    pub(super) state: LifecycleState,
    /// The workspace's name.
    pub(super) name: String,
    /// The workspace's directory.
    pub(super) path: String,
    /// What happens to the workspace's directory: `removed`, `missing` when
    /// it was already gone, or `kept` when it still holds other files.
    pub(super) directory: DirectoryFate,
    /// The branches that `mxv remove --archived` deletes because a restore
    /// that stopped created them, or empty for every other removal.
    pub(super) branches_deleted: Vec<DeletedBranchRow>,
    /// What happens to each checkout and its branch.
    pub(super) checkouts: Vec<CheckoutRemovalRow>,
    /// Whether `--force` allowed discarding uncommitted changes, untracked
    /// files and ignored files.
    pub(super) force: bool,
    /// Whether `--delete-unmerged` allowed deleting commits that no other
    /// branch holds.
    pub(super) delete_unmerged: bool,
    /// The ignored build directories, such as `app: target/`, that the
    /// removal deletes without asking, because a build makes them again.
    pub(super) disposable: Vec<String>,
    /// The changes and other ignored paths, such as `app: .env`, that
    /// the removal discards because of `--force`.
    pub(super) discarded: Vec<String>,
    /// The workspace's docker containers, running or stopped, that the
    /// removal removes.
    pub(super) containers: Vec<String>,
    /// The docker volumes that the removal deletes because of
    /// `--delete-volumes`, which are its named volumes.
    pub(super) volumes: Vec<String>,
    /// The directory of the workspace's service data, which holds its
    /// PostgreSQL cluster and the secret that its passwords derive from,
    /// and which the removal deletes, or null when it has none.
    pub(super) services: Option<String>,
    /// The paths of `disposable` that only the repository's own `mxv.toml`
    /// declares disposable, which mxv deletes only after the person
    /// confirmed them at the prompt or passed `--force`.
    pub(super) manifest_paths: Vec<String>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest, or why its paths
    /// wait for a confirmation.
    pub(super) warnings: Vec<String>,
    /// The workspace manifest that the removal deletes, which a person may
    /// have edited by hand, or null when the workspace has none.
    pub(super) manifest_deleted: Option<String>,
    /// The references that `mxv remove --archived` deleted, or empty for
    /// the removal of a workspace.
    pub(super) pins: Vec<String>,
    /// Whether the result reports the deletion of an archive.
    #[serde(skip)]
    pub(super) of_archive: bool,
    /// How many Keychain items the removal deleted.
    #[serde(skip)]
    pub(super) secrets: usize,
    /// Whether the result reports a dry run, which changed nothing.
    #[serde(skip)]
    pub(super) planned: bool,
}

/// What `mxv remove` does to one checkout and its branch.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckoutRemovalRow {
    /// The repository's name.
    pub(super) name: String,
    /// The checkout's directory.
    pub(super) path: String,
    /// What happens to the checkout: `removed`, or `missing` when it was
    /// already gone.
    pub(super) checkout: DirectoryFate,
    /// The checkout's branch.
    pub(super) branch: String,
    /// The repository that holds the branch, for the text that says how to
    /// delete a branch that the removal kept.
    #[serde(skip)]
    pub(super) repository: String,
    /// What happens to the branch: `deleted` when its commits are all on
    /// its base, `kept_unmerged` when it holds other commits, which
    /// `--delete-unmerged` would delete, `deleted_unmerged` when
    /// `--delete-unmerged` deletes such commits, `kept_moved` when it
    /// pointed at another commit when the removal came to delete it than
    /// when mxv planned the removal, or `missing` when it was already gone.
    pub(super) branch_fate: BranchState,
    /// The number of commits on the branch that are not on its base, or
    /// null when the base that the record names is gone, so the number is
    /// unknown and the branch counts as unmerged, or when the branch moved
    /// after mxv planned the removal.
    pub(super) unmerged_commits: Option<u32>,
    /// The number of commits that `--delete-unmerged` allowed the removal to
    /// delete: commits of a clone, and of the submodules of a clone or a
    /// worktree, that origin does not hold, commits on a worktree's detached
    /// `HEAD` that no branch holds, and commits of a repository in the checkout
    /// that git does not track which no remote of it holds.
    pub(super) stray_commits: u32,
    /// The parts of `stray_commits`, as [`lost_commits`] prints them.
    #[serde(skip)]
    pub(super) lost: Vec<String>,
    /// The number of stash entries of a clone, which `--force` allowed
    /// the removal to delete, or 0 for a worktree.
    pub(super) stashes: u32,
}

/// What `mxv remove` does to a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DirectoryFate {
    /// The directory is removed.
    Removed,
    /// The directory was already gone.
    Missing,
    /// The directory stays, because it still holds other files.
    Kept,
}

/// What `mxv remove` does to a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BranchState {
    /// The branch is deleted, because its commits are all on its base.
    Deleted,
    /// The branch stays, because it holds commits that are not on its base.
    KeptUnmerged,
    /// The branch is deleted with commits that are not on its base.
    DeletedUnmerged,
    /// The branch stays, because it moved after mxv planned the removal,
    /// so it may hold work that mxv did not show.
    KeptMoved,
    /// The branch was already gone.
    Missing,
}

impl From<Fate> for DirectoryFate {
    fn from(fate: Fate) -> Self {
        match fate {
            Fate::Removed => Self::Removed,
            Fate::Missing => Self::Missing,
            Fate::Kept => Self::Kept,
        }
    }
}

/// Returns the state of a branch and its number of unmerged commits.
fn branch_state(fate: BranchFate) -> (BranchState, Option<u32>) {
    match fate {
        BranchFate::Deleted => (BranchState::Deleted, Some(0)),
        BranchFate::KeptUnmerged { commits } => (BranchState::KeptUnmerged, commits),
        BranchFate::DeletedUnmerged { commits } => (BranchState::DeletedUnmerged, commits),
        BranchFate::KeptMoved => (BranchState::KeptMoved, None),
        BranchFate::Missing => (BranchState::Missing, Some(0)),
    }
}

impl From<&CheckoutRemoval> for CheckoutRemovalRow {
    fn from(removal: &CheckoutRemoval) -> Self {
        let (branch_fate, unmerged_commits) = branch_state(removal.branch);
        Self {
            name: removal.checkout.name.clone(),
            path: removal.checkout.path.display().to_string(),
            checkout: removal.directory.into(),
            branch: removal.checkout.branch.clone(),
            repository: removal.checkout.source.display().to_string(),
            branch_fate,
            unmerged_commits,
            stray_commits: removal.lost_commits(),
            lost: lost_commits(removal),
            stashes: u32::try_from(removal.stashes().len()).unwrap_or(u32::MAX),
        }
    }
}

/// Returns the commits that `removal` loses, in one text for the checkout and one
/// for each submodule or repository inside it that is counted apart, such as
/// `2 commits of the checkout "/w/app" that are not on origin`.
pub(crate) fn lost_commits(removal: &CheckoutRemoval) -> Vec<String> {
    let checkout = format!(
        "the checkout {}",
        in_quotes(&removal.checkout.path.display())
    );
    let not_on_origin = |count: u32| {
        let are = if count == 1 { "is" } else { "are" };
        format!("that {are} not on origin")
    };
    let apart: u32 = removal.apart.iter().map(|one| one.commits).sum();
    let own = removal.lost_commits().saturating_sub(apart);
    let mut lost = Vec::new();
    if own > 0 {
        let why = match &removal.kind {
            RemovalKind::Worktree { .. } => "that no branch holds".to_owned(),
            RemovalKind::Clone { .. } => not_on_origin(own),
        };
        lost.push(format!("{} of {checkout} {why}", commits(own)));
    }
    for one in &removal.apart {
        let (count, path) = (commits(one.commits), in_quotes(&one.path));
        lost.push(match one.by {
            HeldBy::Checkout | HeldBy::Submodule => format!(
                "{count} of the submodule {path} in {checkout} {}",
                not_on_origin(one.commits)
            ),
            HeldBy::Repository => format!(
                "{count} of the repository {path} in {checkout}, which no remote of it holds"
            ),
        });
    }
    lost
}

/// Returns `count` stash entries in words, such as `1 stash entry`.
pub(crate) fn stashes(count: u32) -> String {
    if count == 1 {
        "1 stash entry".to_owned()
    } else {
        format!("{count} stash entries")
    }
}

/// Returns `count` commits as words, such as `1 commit` or `3 commits`.
fn commits(count: u32) -> String {
    if count == 1 {
        "1 commit".to_owned()
    } else {
        format!("{count} commits")
    }
}

/// Returns why a branch counts as unmerged: the number of its commits that
/// are not on its base, or that its base is gone.
pub(super) fn unmerged(count: Option<u32>) -> String {
    match count {
        Some(1) => "it holds 1 commit that is not on its base".to_owned(),
        Some(count) => format!("it holds {count} commits that are not on its base"),
        None => "its base is gone, so mxv cannot tell whether its commits are merged".to_owned(),
    }
}
