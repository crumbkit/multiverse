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

/// The commits that one repository of a checkout holds and no remote does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCommits {
    /// Which repository it is.
    pub by: HeldBy,
    /// Its path, relative to the checkout: empty for the checkout itself, and
    /// the name of a submodule whose files are gone.
    pub path: String,
    /// Whether it is a submodule whose files are gone, so only its git
    /// directory is left.
    pub gone: bool,
    /// A directory in which git answers for the repository.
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
        let gone = if self.gone {
            ", whose files are gone"
        } else {
            ""
        };
        let of = match self.by {
            HeldBy::Checkout => String::new(),
            HeldBy::Submodule => format!(" of the submodule {}{gone}", self.path),
            HeldBy::Repository => format!(" of {}{gone}", self.path),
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
        matches!(
            self,
            Self::Submodule | Self::SubmoduleName(_) | Self::SubmoduleDepth(_)
        )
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
