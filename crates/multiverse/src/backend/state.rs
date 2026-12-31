//! What a backend reports about repositories, checkouts and references.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{Files, Unread};

/// A repository that a workspace can check out: its top-level directory
/// and the name that its checkout directory takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// The repository's top-level directory, as an absolute path.
    pub root: PathBuf,
    /// The last component of `root`, such as `app`, which names the
    /// repository's checkout inside a workspace.
    pub name: String,
}

/// The work of one initialised submodule of a checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SubmoduleWork {
    /// The submodule's path, relative to the checkout.
    pub path: String,
    /// Its uncommitted changes, untracked paths and ignored paths.
    pub changes: Changes,
    /// The commit of each of its stash entries.
    pub stashes: Vec<String>,
    /// Each of its commits that no remote branch holds.
    pub commits: Vec<String>,
    /// Whether [`Backend::unpushed_commits`](super::Backend::unpushed_commits)
    /// of the checkout leaves out those commits, because the submodule's git
    /// directory does not lie below `.git/modules`.
    pub apart: bool,
    /// A directory in which git answers for the submodule: its folder, or its
    /// git directory when `files` is not [`Files::Present`].
    pub dir: PathBuf,
    /// What its folder holds.
    pub files: Files,
}

impl SubmoduleWork {
    /// Reports whether it holds commits that
    /// [`Backend::unpushed_commits`](super::Backend::unpushed_commits) leaves
    /// out.
    pub(crate) fn holds_apart(&self) -> bool {
        self.apart && !self.commits.is_empty()
    }
}

/// A worktree made from a clone, which needs the clone's git directory.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LinkedWorktree {
    /// Its directory.
    pub path: String,
    /// The commit of its `HEAD`, or `None` when git names none.
    pub head: Option<String>,
}

/// A git operation that can stand paused in a checkout, whose state its git
/// directory holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operation {
    /// `git merge`, paused on a conflict.
    Merge,
    /// `git rebase`, paused on a conflict or an `edit`.
    Rebase,
    /// `git cherry-pick` of one commit.
    CherryPick,
    /// `git revert` of one commit.
    Revert,
    /// A sequence of cherry-picks or reverts.
    Sequence,
    /// `git bisect`.
    Bisect,
}

/// A git operation that stands paused in a checkout or in one of its
/// submodules.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Paused {
    /// The directory that the operation stands paused in, relative to the
    /// checkout: empty for the checkout itself, or a submodule's path with
    /// `/` after it.
    pub at: String,
    /// The operation.
    pub operation: Operation,
}

/// A file or a submodule that the index hides from `git status` and that
/// differs from the index.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Hidden {
    /// The directory whose index marks the file, relative to the checkout:
    /// empty for the checkout itself, or a submodule's path with `/` after it.
    pub at: String,
    /// The file, relative to `at`.
    pub path: String,
    /// Whether the file is marked skip-worktree. Otherwise it is marked
    /// assume-unchanged.
    pub skip_worktree: bool,
    /// Whether the path is a submodule, which has another commit checked out
    /// than the index names.
    pub submodule: bool,
}

/// What `git status` does not show about a checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Concealed {
    /// Each repository inside the checkout that git does not track, which
    /// `git add` would store as a commit id without its files.
    pub nested: Vec<String>,
    /// Each file of the checkout or of an initialised submodule that is marked
    /// skip-worktree or assume-unchanged and differs from the index.
    pub hidden: Vec<Hidden>,
    /// Each initialised submodule, parents before the submodules inside
    /// them.
    pub submodules: Vec<SubmoduleWork>,
    /// Each file below the checkout that no listing of git accounts for,
    /// such as a file in a submodule directory that is not initialised.
    pub unlisted: Vec<String>,
    /// Each git operation that stands paused.
    pub paused: Vec<Paused>,
    /// The stashes and commits of each git directory of a submodule that no
    /// folder leads to: the submodule's files are gone, as after `git submodule
    /// deinit`, with its name as its path, or its folder holds another
    /// repository.
    pub orphaned: Vec<SubmoduleWork>,
    /// Each submodule that mxv cannot read.
    pub unread: Vec<Unread>,
    /// Each folder that can hold a repository which `git status` does not
    /// show: one with a `.git` whose files the checkout or a submodule tracks,
    /// and the folder of a submodule that is not initialised.
    pub folders: Vec<String>,
    /// The git directory of the checkout and of each submodule.
    pub git_dirs: BTreeSet<PathBuf>,
}

/// A stash entry of a clone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StashEntry {
    /// The stash's commit.
    pub commit: String,
    /// The message of its reflog entry, such as `WIP on main: 4b825dc Fix`.
    pub message: String,
}

/// The two commits that keep a checkout's uncommitted work, which nothing
/// but the archive's pins names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WipCommits {
    /// The commit of the index, whose parent is `HEAD`.
    pub index: String,
    /// The commit of the working files, whose parents are `HEAD` and
    /// `index`.
    pub worktree: String,
}

/// The trees of a checkout's index and of its working files, which a
/// commit of its uncommitted work would hold.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WipTrees {
    /// The tree of the index.
    pub index: String,
    /// The tree of the working files, without the ignored ones.
    pub worktree: String,
}

/// A file of a checkout's uncommitted work, with its size.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LargeFile {
    /// The file, relative to the checkout.
    pub path: String,
    /// The file's size in bytes.
    pub bytes: u64,
    /// Whether git does not track the file.
    pub untracked: bool,
}

/// The repository that holds a reference, and how git must be told about
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefHolder<'a> {
    /// A bare mirror, which each git command names as its git directory.
    Mirror(&'a Path),
    /// A repository with a work tree, which git discovers from the path.
    Repository(&'a Path),
}

impl<'a> RefHolder<'a> {
    /// Returns the path of the repository.
    #[must_use]
    pub fn path(self) -> &'a Path {
        match self {
            Self::Mirror(path) | Self::Repository(path) => path,
        }
    }
}

/// The names in a clone that its mirror does not hold, which a rebuilt
/// clone does not have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LocalNames {
    /// Each linked worktree made from the clone, by its directory, which
    /// stops working when the clone is deleted.
    pub worktrees: Vec<String>,
    /// Each remote other than `origin`.
    pub remotes: Vec<String>,
    /// Each hook in the clone's git directory.
    pub hooks: Vec<String>,
    /// The name of each key of the clone's own configuration that a new
    /// clone does not write with the same value. The values may be secrets,
    /// so they stay out. A key of a remote in `remotes`, and a mark that a
    /// tool writes for itself, are left out.
    pub config: Vec<String>,
    /// Each rule of the clone's `info/exclude` that the person's repository
    /// does not hold, which is where a rebuilt clone takes its rules from.
    pub excludes: Vec<String>,
    /// Each rule of the clone's own `info/attributes`.
    pub attributes: Vec<String>,
    /// Whether the clone holds contents of Git LFS, which no archive keeps.
    pub lfs_objects: bool,
    /// Whether the branch that is checked out tracks a branch of an address
    /// that holds a user name or a password, which no archive records.
    pub hides_upstream: bool,
    /// The digest of the values of the clone's own configuration and of the
    /// bytes of its hooks, for telling whether one changed.
    pub digest: String,
}

/// The changes in a checkout that removing it would delete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Changes {
    /// One line for each uncommitted change or untracked path, as
    /// `git status --porcelain` prints it, such as `?? notes.md`.
    pub changed: Vec<String>,
    /// Each path that the repository's ignore rules ignore, such as
    /// `target/` or `.env`. An ignored directory is one path.
    pub ignored: Vec<String>,
    /// Each submodule, at any depth, whose git directory the checkout does not
    /// keep. mxv does not read its changes, so `changed` leaves them out.
    pub unread: Vec<Unread>,
}

/// What a checkout has checked out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Head {
    /// The top-level directory of the repository that git reads in the
    /// checkout, or `None` when git finds no repository there. It differs
    /// from the checkout when the checkout lost its `.git` inside another
    /// repository.
    pub toplevel: Option<PathBuf>,
    /// The branch that `HEAD` names, such as `triage`, or `None` for a
    /// detached `HEAD`.
    pub branch: Option<String>,
    /// The commit that `HEAD` names, or `None` before the first commit.
    pub commit: Option<String>,
}

/// A checkout as its repository lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Listed {
    /// The commit that the checkout's `HEAD` names, or `None` for a
    /// checkout whose `HEAD` names no commit yet.
    pub head: Option<String>,
    /// Whether the checkout's `HEAD` is detached from every branch.
    pub detached: bool,
    /// The lock of the checkout: `None` when it is unlocked, and the lock's
    /// reason otherwise, which is empty when the lock gives none. `git
    /// worktree add` locks a new checkout with the reason
    /// [`INITIALIZING`] until it finishes, so a killed run leaves that lock.
    pub locked: Option<String>,
}

/// The lock reason that `git worktree add` gives a checkout while it makes
/// it.
pub const INITIALIZING: &str = "initializing";

/// The branches of an origin, as one listing of its references gave them.
/// The names are the origin's own text, which other people wrote, so a name
/// reaches git, a printed command or a file only as a
/// [`BranchName`](crate::BranchName).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OriginHeads {
    /// The branch that the origin's `HEAD` names, or `None` when it names
    /// no branch.
    pub default: Option<String>,
    /// Each branch's name, without `refs/heads/`, and the id of its commit.
    pub branches: Vec<(String, String)>,
    /// Each tag's name, without `refs/tags/`, and the id of the object that it
    /// names, which is the tag object of an annotated tag.
    pub tags: Vec<(String, String)>,
    /// The id of the commit at the head of the pull request that the caller
    /// asked about, or `None` when the origin listed no such pull request.
    pub pull_request: Option<String>,
}

impl OriginHeads {
    /// Returns the name of each branch at the commit `id`, in the order of
    /// the listing.
    pub fn at<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> {
        self.branches
            .iter()
            .filter(move |(_, at)| at == id)
            .map(|(name, _)| name.as_str())
    }
}
