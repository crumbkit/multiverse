//! Why an archive cannot read a checkout. The archive decides the reason
//! once, so a caller that names the repair reads the decision and does not
//! look at the checkout again.

use std::fmt;
use std::path::PathBuf;

use crate::backend::{Backend, Head};
use crate::printable::{in_quotes, path_in_quotes};
use crate::record::Checkout;
use crate::workspaces::Workspaces;

/// Why an archive cannot read a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnusableReason {
    /// An `add` stopped before it finished the checkout.
    AddUnfinished,
    /// The checkout's directory is gone.
    DirectoryGone,
    /// The checkout has no `.git`, and mxv knows no command that makes it.
    GitGone,
    /// The checkout has a `.git`, and git finds no repository through it.
    GitUnreadable,
    /// git reads the checkout, and its `HEAD` names no commit, such as on a
    /// branch before its first commit.
    NoCommit,
    /// A symbolic link is at this path, in place of the checkout or of the
    /// workspace's directory.
    Link(PathBuf),
    /// The directory is not a clone whose `.git` is a directory.
    NotListed,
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
            Self::GitGone | Self::GitUnreadable | Self::NoCommit => {
                formatter.write_str("its HEAD names no commit")
            }
            Self::Link(_) | Self::NotListed => {
                formatter.write_str("it is a symbolic link, or its repository does not list it")
            }
            Self::Blocked(entries) => write!(
                formatter,
                "mxv cannot read or empty {}; give yourself read and write access, then archive again",
                entries.iter().map(in_quotes).collect::<Vec<_>>().join(", ")
            ),
            Self::ManifestLinked(manifest) => write!(
                formatter,
                "the workspace manifest {} has another hard link, and a restored copy would be a file of its own",
                path_in_quotes(manifest)
            ),
            Self::Unexpected(plan) => {
                write!(
                    formatter,
                    "the removal plan refused it unexpectedly: {plan}",
                    plan = in_quotes(&plan)
                )
            }
        }
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns why the `HEAD` of `checkout`, which git reads as `head`,
    /// names no commit.
    pub(super) fn why_no_commit(&self, checkout: &Checkout, head: &Head) -> UnusableReason {
        let git = checkout.path.join(".git").symlink_metadata();
        if git.is_err() {
            UnusableReason::GitGone
        } else if head.toplevel.is_none() {
            UnusableReason::GitUnreadable
        } else {
            UnusableReason::NoCommit
        }
    }
}
