//! The state of a workspace, which says where it is in its life, and its
//! kind, which says how its checkouts are made.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::archive::ArchiveId;

/// How a workspace's checkouts are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceKind {
    /// Each checkout is a git worktree of the person's repository, sharing
    /// its `.git`, hooks, config and branches. mxv made workspaces this way
    /// before it made clones, and a record without a `kind` is one.
    #[default]
    Worktree,
    /// Each checkout is a `git clone --shared` of a bare mirror that mxv
    /// keeps, with a `.git` of its own, so nothing in the checkout can
    /// change the person's repository or another workspace.
    Clone,
}

impl WorkspaceKind {
    /// Reports whether the kind is [`WorkspaceKind::Worktree`], which a
    /// record leaves out.
    #[must_use]
    pub fn is_worktree(&self) -> bool {
        *self == Self::Worktree
    }
}

/// Where a workspace is in its life, which its record stores. JSON writes
/// `"creating"`, `"live"` and `{"retiring": {"archive": "<id>"}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum WorkspaceState {
    /// `mxv new` wrote the record and has not finished the workspace's
    /// checkouts. The record names checkouts that may be missing or
    /// partial.
    Creating,
    /// `mxv new` or `mxv restore` finished the workspace.
    Live,
    /// `mxv archive` started to archive the workspace into the archive
    /// `archive`, and wrote this before it wrote the archive's record.
    /// Every command that `live` allows still runs. An abandon, which a
    /// refused archive or `mxv repair` runs while the archive has deleted
    /// no checkout, moves the workspace back to `live`.
    #[non_exhaustive]
    Retiring {
        /// The id of the archive that retires the workspace.
        archive: ArchiveId,
    },
}

impl WorkspaceState {
    /// Returns the state of a workspace that the archive `archive` retires.
    #[must_use]
    pub const fn retiring(archive: ArchiveId) -> Self {
        Self::Retiring { archive }
    }

    /// Returns the id of the archive that retires the workspace, or `None`
    /// when no archive does.
    #[must_use]
    pub const fn archive(&self) -> Option<&ArchiveId> {
        match self {
            Self::Retiring { archive } => Some(archive),
            Self::Creating | Self::Live => None,
        }
    }
}

impl fmt::Display for WorkspaceState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Creating => formatter.write_str("creating"),
            Self::Live => formatter.write_str("live"),
            Self::Retiring { archive } => write!(formatter, "retiring into the archive {archive}"),
        }
    }
}
