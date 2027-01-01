//! The record of one checkout of a workspace.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The version-control system that made a checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum BackendKind {
    /// git, with the checkout as a shared clone of a bare mirror.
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
    /// The bare mirror of the checkout's origin whose objects this
    /// `git clone --shared` checkout borrows.
    pub mirror: PathBuf,
}

impl Checkout {
    /// Returns the checkout of the repository `name` at `source`, in the
    /// directory `path`, on `branch` from `base`, cloned from `mirror`.
    #[must_use]
    pub fn new(
        name: String,
        source: &Path,
        path: PathBuf,
        branch: String,
        base: String,
        mirror: PathBuf,
    ) -> Self {
        Self {
            name,
            backend: BackendKind::Git,
            source: source.to_path_buf(),
            path,
            branch,
            base,
            commit: None,
            mirror,
        }
    }

    /// Returns the bare mirror whose objects this clone borrows.
    #[must_use]
    pub fn mirror(&self) -> &Path {
        &self.mirror
    }

    /// Returns the person's repository that the checkout was made from, or
    /// `None` for a clone made from an origin, whose `source` is its mirror
    /// and has no working tree to copy ignored directories or exclude rules
    /// from.
    #[must_use]
    pub fn working_source(&self) -> Option<&Path> {
        (self.mirror.as_path() != self.source.as_path()).then_some(self.source.as_path())
    }
}
