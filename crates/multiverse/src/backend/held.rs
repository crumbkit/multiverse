//! The commits that a removal of a checkout would lose, by the repository that
//! holds them.

use std::fmt;
use std::path::PathBuf;

/// Which repository of a checkout holds commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldBy {
    /// The clone or the worktree itself.
    Checkout,
    /// A submodule.
    Submodule,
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

/// The stash entries held by one submodule kept under `.git/modules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmoduleStashes {
    /// Its path relative to the checkout, or its module name when its files are gone.
    pub path: String,
    /// What its folder holds.
    pub files: Files,
    /// A directory in which git answers for the submodule: its folder, or its
    /// git directory when `files` is not [`Files::Present`].
    pub dir: PathBuf,
    /// Each stash commit id.
    pub stashes: Vec<String>,
}
