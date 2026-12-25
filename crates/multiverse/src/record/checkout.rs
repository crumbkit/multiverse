//! The record of one checkout of a workspace, and what made it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::WorkspaceKind;

/// The version-control system that made a checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum BackendKind {
    /// git, with the checkout as a git worktree.
    Git,
}

/// One repository's checkout inside a workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Checkout {
    /// The name of the checkout's directory, its folder, such as `app`. It
    /// is the repository's name, the last component of `source`, unless
    /// the person gave the checkout another folder with `--as`.
    pub name: String,
    /// The version-control system that made the checkout.
    pub backend: BackendKind,
    /// The top-level directory of the repository that the checkout belongs
    /// to. A clone that `mxv new` or `mxv add` made from an origin, with no
    /// repository of the person's, holds its mirror's directory here, which
    /// has no working tree.
    pub source: PathBuf,
    /// The checkout's directory.
    pub path: PathBuf,
    /// The branch that the checkout was created on.
    pub branch: String,
    /// The remote branch that the branch started from, such as
    /// `refs/remotes/origin/main`.
    pub base: String,
    /// The commit that the branch started at, or `None` for a planned
    /// checkout that a dry run reports, and for a checkout that `mxv new`
    /// or `mxv add` wrote into the record before it made it and did not
    /// finish.
    pub commit: Option<String>,
    /// How the checkout was made. The record writes a clone's mirror as
    /// `mirror` and leaves the key out for a worktree. A record whose
    /// checkouts do not match its [`Workspace::kind`] is corrupt.
    ///
    /// [`Workspace::kind`]: crate::Workspace::kind
    #[serde(
        rename = "mirror",
        default,
        skip_serializing_if = "Made::is_worktree",
        with = "made_as_mirror"
    )]
    pub made: Made,
}

/// How a checkout was made, which matches its workspace's
/// [`WorkspaceKind`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Made {
    /// A `git clone --shared` of the bare mirror `mirror`, whose objects
    /// the checkout borrows.
    Clone {
        /// The bare mirror of the checkout's origin.
        mirror: PathBuf,
    },
    /// A git worktree of the person's repository. A record's checkout
    /// without a `mirror` is one.
    #[default]
    Worktree,
}

impl Made {
    /// Returns how a clone of the bare mirror `mirror` is made.
    #[must_use]
    pub const fn clone_of(mirror: PathBuf) -> Self {
        Self::Clone { mirror }
    }

    /// Returns the bare mirror of a clone, or `None` for a worktree.
    #[must_use]
    pub fn mirror(&self) -> Option<&Path> {
        match self {
            Self::Clone { mirror } => Some(mirror),
            Self::Worktree => None,
        }
    }

    /// Reports whether the checkout is a worktree, whose record leaves
    /// `mirror` out.
    #[must_use]
    pub const fn is_worktree(&self) -> bool {
        matches!(self, Self::Worktree)
    }

    /// Returns the kind of workspace whose checkouts are made this way.
    #[must_use]
    pub const fn kind(&self) -> WorkspaceKind {
        match self {
            Self::Clone { .. } => WorkspaceKind::Clone,
            Self::Worktree => WorkspaceKind::Worktree,
        }
    }
}

/// Writes [`Checkout::made`] as the record's optional `mirror`, the form
/// that every mxv has written, and reads it back.
mod made_as_mirror {
    use std::path::PathBuf;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Made;

    pub(super) fn serialize<S: Serializer>(made: &Made, serializer: S) -> Result<S::Ok, S::Error> {
        made.mirror().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Made, D::Error> {
        Ok(Option::<PathBuf>::deserialize(deserializer)?.map_or(Made::Worktree, Made::clone_of))
    }
}

impl Checkout {
    /// Returns the checkout of the repository `name` at `source`, in the
    /// directory `path`, on `branch` from `base`, made as `made` says.
    #[must_use]
    pub fn new(
        name: String,
        source: &Path,
        path: PathBuf,
        branch: String,
        base: String,
        made: Made,
    ) -> Self {
        Self {
            name,
            backend: BackendKind::Git,
            source: source.to_path_buf(),
            path,
            branch,
            base,
            commit: None,
            made,
        }
    }

    /// Returns the bare mirror whose objects a clone borrows, or `None` for
    /// a worktree.
    #[must_use]
    pub fn mirror(&self) -> Option<&Path> {
        self.made.mirror()
    }

    /// Returns the person's repository that the checkout was made from, or
    /// `None` for a clone made from an origin, whose `source` is its mirror
    /// and has no working tree to copy ignored directories or exclude rules
    /// from.
    #[must_use]
    pub fn working_source(&self) -> Option<&Path> {
        (self.mirror() != Some(self.source.as_path())).then_some(self.source.as_path())
    }
}
