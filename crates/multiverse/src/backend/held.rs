//! The commits that a removal of a checkout would lose, by the repository that
//! holds them, and the parts of a checkout whose commits mxv cannot tell.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use super::OwnSubmodules;
use crate::printable::in_quotes;

/// Which repository of a checkout holds commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldBy {
    /// The clone or the worktree itself.
    Checkout,
    /// A submodule.
    Submodule,
    /// A repository inside the checkout that git does not track.
    Repository,
}

/// A commit that no remote holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCommit {
    /// The commit.
    pub commit: String,
    /// The first reference that reaches it, such as `refs/heads/draft`, or
    /// `HEAD`. `None` when only the reflog of `HEAD` holds it.
    pub holder: Option<String>,
}

impl HeldCommit {
    /// Returns the commit's short name.
    #[must_use]
    pub fn short(&self) -> &str {
        self.commit.get(..12).unwrap_or(&self.commit)
    }

    /// Returns the branch that holds it, such as `draft`, or `None` when only
    /// something else does, such as a detached `HEAD` or a tag.
    #[must_use]
    pub fn branch(&self) -> Option<&str> {
        self.holder.as_deref()?.strip_prefix("refs/heads/")
    }
}

impl fmt::Display for HeldCommit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let holder = self.holder.as_deref().unwrap_or("the reflog of HEAD");
        write!(formatter, "{} in {holder}", self.short())
    }
}

/// What the folder of a submodule, or of a repository inside a checkout, holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Files {
    /// The files of the repository, whose git directory git finds from there.
    #[default]
    Present,
    /// No repository: the files are gone, and only the git directory is left.
    Gone,
    /// Another repository than the one whose git directory the checkout keeps.
    Replaced,
}

impl Files {
    /// Returns the words after the name of the submodule or the repository.
    #[must_use]
    pub const fn clause(self) -> &'static str {
        match self {
            Self::Present => "",
            Self::Gone => ", whose files are gone",
            Self::Replaced => ", whose folder holds another repository",
        }
    }
}

/// The commits that one repository of a checkout holds and no remote does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCommits {
    /// Which repository it is.
    pub by: HeldBy,
    /// Its path, relative to the checkout: empty for the checkout itself, and
    /// the name of a submodule whose files are gone.
    pub path: String,
    /// What its folder holds.
    pub files: Files,
    /// A directory in which git answers for the repository: its folder, or its
    /// git directory when `files` is not [`Files::Present`].
    pub dir: PathBuf,
    /// Each commit.
    pub commits: Vec<HeldCommit>,
    /// The remote that a push of the commits goes to, or `None` when the
    /// repository has none outside the workspace.
    pub remote: Option<String>,
}

impl HeldCommits {
    /// Returns a text for each commit: its short name, the reference that holds
    /// it and whose repository it is, such as
    /// `1a2b3c4d5e6f in refs/heads/draft of the submodule library`.
    #[must_use]
    pub fn texts(&self) -> Vec<String> {
        let files = self.files.clause();
        let of = match self.by {
            HeldBy::Checkout => String::new(),
            HeldBy::Submodule => format!(" of the submodule {}{files}", self.path),
            HeldBy::Repository => format!(" of {}{files}", self.path),
        };
        let commits = self.commits.iter();
        commits.map(|commit| format!("{commit}{of}")).collect()
    }

    /// Returns the number of the commits.
    #[must_use]
    pub fn count(&self) -> u32 {
        u32::try_from(self.commits.len()).unwrap_or(u32::MAX)
    }
}

/// A part of a checkout that mxv cannot read, so it cannot tell which commits
/// a removal of the checkout would lose. It prints as what the checkout has.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unread {
    /// A submodule that git cannot read.
    Submodule,
    /// The path of a submodule whose name is not UTF-8.
    SubmoduleName(String),
    /// The path of a submodule inside more submodules than mxv reads.
    SubmoduleDepth(String),
    /// The path of a submodule whose git directory lies in its own folder.
    SubmoduleOwnGitDir(String),
    /// A submodule for which the checkout keeps a git directory, and whose folder
    /// holds another repository.
    SubmoduleReplaced {
        /// Its path.
        path: String,
        /// The git directory that the checkout keeps.
        kept: PathBuf,
    },
    /// The path of a submodule whose git directory lies outside the checkout.
    SubmoduleElsewhere(String),
    /// The path of a submodule in whose folder the entry `.git` is no repository.
    SubmoduleDamaged(String),
    /// The path of a repository that git does not track and cannot read.
    Repository(String),
    /// The path of a folder that mxv cannot search for repositories.
    Folder(String),
    /// The path of a folder inside more folders than mxv searches.
    FolderDepth(String),
}

impl Unread {
    /// The most levels of nested submodules that mxv reads.
    pub(crate) const MOST_SUBMODULES: usize = 8;

    /// Reports whether it is a submodule, and otherwise it is or can hold a
    /// repository that git does not track.
    #[must_use]
    pub const fn is_submodule(&self) -> bool {
        matches!(self, Self::Submodule) || self.submodule_path().is_some()
    }

    /// Returns the path of the submodule that it is, when mxv knows it.
    #[must_use]
    pub const fn submodule_path(&self) -> Option<&String> {
        match self {
            Self::SubmoduleName(path)
            | Self::SubmoduleDepth(path)
            | Self::SubmoduleOwnGitDir(path)
            | Self::SubmoduleReplaced { path, .. }
            | Self::SubmoduleElsewhere(path)
            | Self::SubmoduleDamaged(path) => Some(path),
            Self::Submodule | Self::Repository(_) | Self::Folder(_) | Self::FolderDepth(_) => None,
        }
    }

    /// Reports whether `path`, below the checkout, is or lies inside a submodule
    /// whose changes mxv does not read.
    #[must_use]
    pub fn covers(&self, path: &str) -> bool {
        self.hides_changes()
            && self
                .submodule_path()
                .is_some_and(|at| Path::new(path).starts_with(at))
    }

    /// Returns the path of the submodule that it is, when its folder holds another
    /// repository and the checkout keeps the git directory `dir` for it.
    #[must_use]
    pub(crate) fn replaced(&self, dir: &Path) -> Option<&str> {
        let Self::SubmoduleReplaced { path, kept } = self else {
            return None;
        };
        let same = kept == dir
            || matches!((kept.canonicalize(), dir.canonicalize()), (Ok(kept), Ok(dir)) if kept == dir);
        same.then_some(path)
    }

    /// Reports whether it is a submodule whose changes mxv does not read. It reads
    /// the commits of the repository in the folder, unless there is none.
    #[must_use]
    pub const fn hides_changes(&self) -> bool {
        matches!(
            self,
            Self::SubmoduleOwnGitDir(_)
                | Self::SubmoduleReplaced { .. }
                | Self::SubmoduleElsewhere(_)
                | Self::SubmoduleDamaged(_)
        )
    }

    /// Returns what of the checkout a removal deletes that mxv cannot tell.
    #[must_use]
    pub const fn untold(&self) -> &'static str {
        if matches!(self, Self::SubmoduleDamaged(_)) {
            "changes and commits"
        } else if self.hides_changes() {
            "changes"
        } else {
            "commits"
        }
    }

    /// Reports whether it says all that `other` says: they are the same, or `other`
    /// is the repository that the damaged `.git` of this submodule could have been.
    #[must_use]
    pub(crate) fn stands_for(&self, other: &Self) -> bool {
        self == other
            || matches!((self, other), (Self::SubmoduleDamaged(at), Self::Repository(path)) if at == path)
    }

    /// Returns why mxv does not read the changes of the submodule that it is, or
    /// `None` when [`Unread::hides_changes`] is false.
    #[must_use]
    pub fn uncounted(&self) -> Option<String> {
        match self {
            Self::SubmoduleOwnGitDir(path) => Some(format!(
                "{} keeps its git directory in its own folder",
                in_quotes(path)
            )),
            Self::SubmoduleReplaced { path, .. } => Some(format!(
                "the folder {} holds another repository than the checkout expects",
                in_quotes(path)
            )),
            Self::SubmoduleElsewhere(path) => Some(format!(
                "the git directory of {} is outside the checkout's",
                in_quotes(path)
            )),
            Self::SubmoduleDamaged(path) => {
                Some(format!("the .git of {} is no repository", in_quotes(path)))
            }
            Self::Submodule
            | Self::SubmoduleName(_)
            | Self::SubmoduleDepth(_)
            | Self::Repository(_)
            | Self::Folder(_)
            | Self::FolderDepth(_) => None,
        }
    }

    /// Returns it with its path below `prefix`, the path of the checkout around
    /// it, which ends with `/`.
    #[must_use]
    pub(crate) fn below(mut self, prefix: &str) -> Self {
        match &mut self {
            Self::SubmoduleReplaced { path, .. }
            | Self::SubmoduleOwnGitDir(path)
            | Self::SubmoduleName(path)
            | Self::SubmoduleDepth(path)
            | Self::SubmoduleElsewhere(path)
            | Self::SubmoduleDamaged(path)
            | Self::Repository(path)
            | Self::Folder(path)
            | Self::FolderDepth(path) => path.insert_str(0, prefix),
            Self::Submodule => {}
        }
        self
    }
}

impl fmt::Display for Unread {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Submodule => formatter.write_str("a submodule that git cannot read"),
            Self::SubmoduleName(path) => write!(
                formatter,
                "a submodule that mxv cannot read, because its path {} is not UTF-8",
                in_quotes(path)
            ),
            Self::SubmoduleDepth(path) => write!(
                formatter,
                "a submodule that mxv cannot read, because {} lies more than {} levels deep",
                in_quotes(path),
                Self::MOST_SUBMODULES
            ),
            Self::SubmoduleOwnGitDir(_)
            | Self::SubmoduleReplaced { .. }
            | Self::SubmoduleElsewhere(_)
            | Self::SubmoduleDamaged(_) => write!(
                formatter,
                "a submodule that mxv cannot read, because {}",
                self.uncounted().unwrap_or_default()
            ),
            Self::Repository(path) => write!(
                formatter,
                "a repository that git does not track and cannot read, {}",
                in_quotes(path)
            ),
            Self::Folder(path) => write!(
                formatter,
                "a folder that mxv cannot search for repositories, {}",
                in_quotes(path)
            ),
            Self::FolderDepth(path) => write!(
                formatter,
                "a folder that mxv cannot search for repositories, because {} lies more than {} folders deep",
                in_quotes(path),
                crate::disk::MOST_DEPTH
            ),
        }
    }
}

/// Where a checkout can hold repositories that git does not track.
#[derive(Clone, Copy, Debug)]
pub struct RepositorySearch<'a> {
    /// The directory of the workspace. A remote inside it goes with the
    /// checkout, so it holds no commit for good.
    pub workspace: &'a Path,
    /// The checkout.
    pub checkout: &'a Path,
    /// The folders to search, relative to the checkout.
    pub folders: &'a BTreeSet<String>,
    /// The folders below those that the search leaves out.
    pub skip: &'a BTreeSet<String>,
    /// Each git directory whose commits the caller counts by itself.
    pub known: &'a BTreeSet<PathBuf>,
    /// Whether it counts the submodules of the checkout too.
    pub submodules: OwnSubmodules<'a>,
}

/// The repositories inside a checkout that git does not track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Repositories {
    /// Each one that holds commits which none of its remotes holds, and each such
    /// submodule of [`RepositorySearch::submodules`].
    pub held: Vec<HeldCommits>,
    /// What mxv could not read.
    pub unread: Vec<Unread>,
}
