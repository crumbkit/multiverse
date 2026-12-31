//! Why an archive cannot read a checkout. The archive decides the reason
//! once, so a caller that names the repair reads the decision and does not
//! look at the checkout again.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::backend::{Backend, Head, Listed, RefHolder};
use crate::error::Error;
use crate::printable::{in_quotes, path_in_quotes};
use crate::record::Checkout;
use crate::store;
use crate::workspaces::Workspaces;

/// Why an archive cannot read a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnusableReason {
    /// An `add` stopped before it finished the checkout.
    AddUnfinished,
    /// The checkout's directory is gone.
    DirectoryGone,
    /// The checkout is a worktree, and no repository is where the record
    /// says that its repository is.
    RepositoryGone,
    /// The checkout is a worktree whose `.git` file is gone or names another
    /// place, and its repository lists the worktree at a commit, so `git
    /// worktree repair` writes the file again.
    GitFileLost,
    /// The checkout is a worktree that git cannot read, and its repository
    /// does not list it.
    NotListedHead,
    /// The checkout has no `.git`, and mxv knows no command that makes it.
    GitGone,
    /// The checkout has a `.git`, and git finds no repository through it.
    GitUnreadable,
    /// The worktree has no `.git`, because an earlier removal stopped
    /// partway, and git reads another repository there.
    RemovalStopped,
    /// The checkout is a worktree, and a `.git` directory of another
    /// repository, such as `git init` makes, is in place of its `.git` file.
    GitReplaced,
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
    /// The submodule at this path is initialised like one of
    /// [`UnusableReason::Submodule`], and mxv does not read its changes.
    UnreadSubmodule(String),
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
            Self::RepositoryGone
            | Self::GitFileLost
            | Self::GitGone
            | Self::NotListedHead
            | Self::GitReplaced
            | Self::GitUnreadable
            | Self::NoCommit => formatter.write_str("its HEAD names no commit"),
            Self::RemovalStopped => {
                formatter.write_str("it has no .git, because an earlier removal stopped partway")
            }
            Self::Locked(reason) => write!(formatter, "git has locked it: {}", in_quotes(reason)),
            Self::Link(_) | Self::NotListed => {
                formatter.write_str("it is a symbolic link, or its repository does not list it")
            }
            Self::Submodule(path) | Self::UnreadSubmodule(path) => write!(
                formatter,
                "the submodule {} is initialised, and a worktree's submodules stop working when mxv moves the worktree aside",
                in_quotes(path)
            ),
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
        if checkout.made.is_worktree() && git.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
            return UnusableReason::GitReplaced;
        }
        let unread = if git.is_err() {
            UnusableReason::GitGone
        } else if head.toplevel.is_none() {
            UnusableReason::GitUnreadable
        } else {
            return UnusableReason::NoCommit;
        };
        if !checkout.made.is_worktree() {
            return unread;
        }
        if matches!(
            self.backend.repository(&checkout.source),
            Err(Error::RepositoryNotFound { .. })
        ) {
            return UnusableReason::RepositoryGone;
        }
        let (source, path) = (&checkout.source, &checkout.path);
        match self.backend.listed_checkout(source, path) {
            Ok(None) => UnusableReason::NotListedHead,
            // A repair helps only a worktree whose entry is whole.
            Ok(Some(listed)) if git_file_is_lost(path) && self.holds(source, &listed) => {
                UnusableReason::GitFileLost
            }
            Ok(Some(_)) | Err(_) => unread,
        }
    }

    /// Reports whether `repository` holds the commit that `listed` names,
    /// which git prints as zeros for an entry without one.
    fn holds(&self, repository: &Path, listed: &Listed) -> bool {
        listed.head.as_deref().is_some_and(|head| {
            let holder = RefHolder::Repository(repository);
            matches!(self.backend.resolve_commit(holder, head), Ok(Some(_)))
        })
    }
}

/// Reports whether the worktree at `path` has no `.git`, or a `.git` file
/// that names no directory. `git worktree repair` writes such a file, and
/// leaves a directory and a file that names one as they are.
fn git_file_is_lost(path: &Path) -> bool {
    let git = path.join(".git");
    let Ok(found) = git.symlink_metadata() else {
        return true;
    };
    found.is_file()
        && store::read_to_string(&git).is_ok_and(|text| {
            text.strip_prefix("gitdir: ")
                .is_none_or(|named| !path.join(named.trim_end()).is_dir())
        })
}
