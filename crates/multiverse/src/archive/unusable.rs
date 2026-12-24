//! Why an archive cannot read a checkout. The archive decides the reason
//! once, so a caller that names the repair reads the decision and does not
//! look at the checkout again.

use std::fmt;
use std::path::PathBuf;

use crate::backend::Head;
use crate::record::Checkout;

/// Why an archive cannot read a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnusableReason {
    /// An `add` stopped before it finished the checkout.
    AddUnfinished,
    /// The checkout's directory is gone.
    DirectoryGone,
    /// The checkout is a worktree, and its repository is not where the
    /// record says.
    RepositoryGone,
    /// The checkout has no `.git`.
    GitGone,
    /// The checkout has a `.git`, and git finds no repository through it,
    /// as when a worktree's repository no longer lists the worktree.
    GitUnreadable,
    /// The worktree has no `.git`, because an earlier removal stopped
    /// partway, and git reads another repository there.
    RemovalStopped,
    /// git reads the checkout, and its `HEAD` names no commit, such as on a
    /// branch before its first commit.
    NoCommit,
    /// git has locked the worktree, for this reason.
    Locked(String),
    /// A symbolic link is at this path, in place of the checkout or of the
    /// workspace's directory.
    Link(PathBuf),
    /// The directory is no checkout of the record's kind: a worktree that
    /// its repository does not list, or a clone whose `.git` is no
    /// directory.
    NotListed,
    /// The submodule at this path is initialised, and a worktree's
    /// submodules stop working when the archive moves the worktree aside.
    Submodule(String),
    /// mxv cannot read these entries of the workspace's directory, or cannot
    /// empty them.
    Blocked(Vec<String>),
    /// The workspace manifest at this path has another hard link, and a
    /// restored copy would be a file of its own.
    ManifestLinked(PathBuf),
    /// The plan of the removal refused for this reason, which the archive
    /// allows, so it is a defect of multiverse.
    Unexpected(String),
}

impl UnusableReason {
    /// Returns why the `HEAD` of `checkout`, which git reads as `head`,
    /// names no commit.
    pub(super) fn of_head(checkout: &Checkout, head: &Head) -> Self {
        if checkout.made.is_worktree() && !checkout.source.is_dir() {
            Self::RepositoryGone
        } else if checkout.path.join(".git").symlink_metadata().is_err() {
            Self::GitGone
        } else if head.toplevel.is_none() {
            Self::GitUnreadable
        } else {
            Self::NoCommit
        }
    }

    /// Returns why the removal's plan does not own what is at `path`.
    pub(super) fn of_unowned(path: PathBuf) -> Self {
        if path.is_symlink() {
            Self::Link(path)
        } else {
            Self::NotListed
        }
    }
}

impl fmt::Display for UnusableReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AddUnfinished => formatter.write_str("an earlier `mxv add` did not finish it"),
            Self::DirectoryGone => formatter.write_str("its directory is gone"),
            Self::RepositoryGone | Self::GitGone | Self::GitUnreadable | Self::NoCommit => {
                formatter.write_str("its HEAD names no commit")
            }
            Self::RemovalStopped => {
                formatter.write_str("it has no .git, because an earlier removal stopped partway")
            }
            Self::Locked(reason) => write!(formatter, "git has locked it: {reason}"),
            Self::Link(_) | Self::NotListed => {
                formatter.write_str("it is a symbolic link, or its repository does not list it")
            }
            Self::Submodule(path) => write!(
                formatter,
                "the submodule {path} is initialised, and a worktree's submodules stop working when mxv moves the worktree aside"
            ),
            Self::Blocked(entries) => write!(
                formatter,
                "mxv cannot read or empty {}; give yourself read and write access, then archive again",
                entries.join(", ")
            ),
            Self::ManifestLinked(manifest) => write!(
                formatter,
                "the workspace manifest {} has another hard link, and a restored copy would be a file of its own",
                manifest.display()
            ),
            Self::Unexpected(plan) => {
                write!(
                    formatter,
                    "the removal plan refused it unexpectedly: {plan}"
                )
            }
        }
    }
}
