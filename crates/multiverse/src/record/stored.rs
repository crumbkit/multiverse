//! The versions of the record form, and the reading of a stored record of
//! each version as a [`Workspace`].

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use phase::WorkspaceId;
use serde::{Deserialize, Serialize};

use super::{BackendKind, BoardMount, Checkout, Reclaimed, Workspace, WorkspaceState};
use crate::name::WorkspaceName;
use crate::printable::{in_quotes, path_in_quotes};

/// The highest version of the record form that this version of multiverse
/// reads. A record with a higher version is refused (DUR-3). Version 1 was
/// a legacy workspace of git worktrees, which this version refuses with
/// recovery instructions. Version 2 is a workspace of clones (`"kind": "clone"`).
/// Version 3 adds the stable `id`, and every record that holds one has at
/// least version 3, so an older mxv refuses the record rather than dropping
/// the id when it rewrites it. Version 4 is a workspace with more than one
/// checkout, whose workspace manifest's paths are relative to the
/// workspace's directory, so an older mxv refuses it rather than reading
/// those paths relative to each checkout.
pub const RECORD_VERSION: u32 = MULTI_CHECKOUT_RECORD_VERSION;

/// The version of the record form of a workspace with more than one
/// checkout.
pub const MULTI_CHECKOUT_RECORD_VERSION: u32 = 4;

/// The version of the record form of a workspace with one checkout and a
/// stable id.
pub const ID_RECORD_VERSION: u32 = 3;

/// The version of the record form of a workspace of clones without a
/// stable id.
pub const CLONE_RECORD_VERSION: u32 = 2;

/// The serialized `kind` value written to workspace and archive records for
/// compatibility with earlier versions.
pub(crate) const CLONE_KIND: &str = "clone";

/// A stored checkout before validation.
#[derive(Deserialize)]
struct StoredCheckout {
    /// [`Checkout::name`].
    name: String,
    /// [`Checkout::backend`].
    backend: BackendKind,
    /// [`Checkout::source`].
    source: PathBuf,
    /// [`Checkout::path`].
    path: PathBuf,
    /// [`Checkout::branch`].
    branch: String,
    /// [`Checkout::base`].
    base: String,
    /// [`Checkout::commit`].
    commit: Option<String>,
    /// [`Checkout::mirror`], absent in legacy worktree records.
    #[serde(default)]
    mirror: Option<PathBuf>,
}

/// A workspace record as the store reads it, whose state an older mxv may
/// have left out. [`Workspace`] reads through it.
#[derive(Deserialize)]
pub(super) struct StoredWorkspace {
    /// [`Workspace::version`].
    version: u32,
    /// The record's `kind` (`"clone"`, or absent / `"worktree"` in a legacy
    /// worktree record).
    #[serde(default)]
    kind: Option<String>,
    /// [`Workspace::id`].
    #[serde(default)]
    id: Option<WorkspaceId>,
    /// [`Workspace::state`], or `None` in a record that an older mxv wrote.
    #[serde(default)]
    state: Option<WorkspaceState>,
    /// [`Workspace::name`].
    name: WorkspaceName,
    /// [`Workspace::path`].
    path: PathBuf,
    /// [`Workspace::checkouts`].
    checkouts: Vec<StoredCheckout>,
    /// [`Workspace::ports`].
    #[serde(default)]
    ports: BTreeMap<String, u16>,
    /// [`Workspace::pinned`].
    #[serde(default)]
    pinned: bool,
    /// [`Workspace::reclaimed`].
    #[serde(default)]
    reclaimed: Option<Reclaimed>,
    /// [`Workspace::board_mounts`].
    #[serde(default)]
    board_mounts: Vec<BoardMount>,
}

/// The serialized form of a [`Workspace`], keeping `"kind": "clone"` on disk
/// so earlier versions of mxv continue to read records written by this one.
#[derive(Serialize)]
pub(super) struct WrittenWorkspace<'a> {
    /// [`Workspace::version`].
    pub(super) version: u32,
    /// Always `"clone"`.
    pub(super) kind: &'static str,
    /// [`Workspace::id`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) id: &'a Option<WorkspaceId>,
    /// [`Workspace::state`].
    pub(super) state: &'a WorkspaceState,
    /// [`Workspace::name`].
    pub(super) name: &'a WorkspaceName,
    /// [`Workspace::path`].
    pub(super) path: &'a PathBuf,
    /// [`Workspace::checkouts`].
    pub(super) checkouts: &'a [Checkout],
    /// [`Workspace::ports`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) ports: &'a BTreeMap<String, u16>,
    /// [`Workspace::pinned`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) pinned: bool,
    /// [`Workspace::reclaimed`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reclaimed: &'a Option<Reclaimed>,
    /// [`Workspace::board_mounts`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) board_mounts: &'a Vec<BoardMount>,
}

/// Why a stored workspace record could not be loaded as a clone workspace.
#[derive(Debug)]
pub(super) enum InvalidStoredWorkspace {
    /// A legacy version-1 or `kind: "worktree"` record, which this version
    /// refuses without touching any files on disk.
    LegacyWorktree {
        /// The checkout paths named in the record (or the workspace path when
        /// the record lists none).
        paths: Vec<PathBuf>,
    },
    /// A record with an unrecognized `kind` value.
    UnknownKind(String),
    /// A clone record whose checkout names no mirror.
    MissingMirror(String),
}

impl fmt::Display for InvalidStoredWorkspace {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegacyWorktree { paths } => {
                let places = paths
                    .iter()
                    .map(|path| path_in_quotes(path))
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    formatter,
                    "legacy git worktree workspaces are no longer supported; no files were touched — inspect {places} for uncommitted work, remove the git worktree with `git worktree remove`, and move this record file aside"
                )
            }
            Self::UnknownKind(kind) => {
                write!(formatter, "unknown workspace kind {}", in_quotes(kind))
            }
            Self::MissingMirror(folder) => write!(
                formatter,
                "the checkout {} of a workspace of clones names no mirror",
                in_quotes(folder)
            ),
        }
    }
}

impl TryFrom<StoredWorkspace> for Workspace {
    type Error = InvalidStoredWorkspace;

    fn try_from(stored: StoredWorkspace) -> Result<Self, Self::Error> {
        let legacy_worktree = stored.version == 1
            || stored.kind.is_none()
            || stored.kind.as_deref() == Some("worktree");
        if legacy_worktree {
            let mut paths: Vec<PathBuf> = stored
                .checkouts
                .iter()
                .map(|checkout| checkout.path.clone())
                .collect();
            if paths.is_empty() {
                paths.push(stored.path);
            }
            return Err(InvalidStoredWorkspace::LegacyWorktree { paths });
        }
        if let Some(kind) = stored.kind.as_deref()
            && kind != CLONE_KIND
        {
            return Err(InvalidStoredWorkspace::UnknownKind(kind.to_owned()));
        }
        let mut checkouts = Vec::with_capacity(stored.checkouts.len());
        for checkout in stored.checkouts {
            let Some(mirror) = checkout.mirror else {
                return Err(InvalidStoredWorkspace::MissingMirror(checkout.name));
            };
            checkouts.push(Checkout {
                name: checkout.name,
                backend: checkout.backend,
                source: checkout.source,
                path: checkout.path,
                branch: checkout.branch,
                base: checkout.base,
                commit: checkout.commit,
                mirror,
            });
        }
        // An older mxv wrote no state (or wrote `retiring` during an
        // interrupted archive). Legacy `retiring` records read as `Live` so
        // they are never stuck in an unreachable state. For records without a
        // state, only a clone workspace whose checkouts all lack a commit is
        // one that `mxv new` did not finish.
        let state = match stored.state {
            Some(WorkspaceState::Creating) => WorkspaceState::Creating,
            Some(WorkspaceState::Live | WorkspaceState::Retiring { .. }) => WorkspaceState::Live,
            None => {
                let unfinished = !checkouts.is_empty()
                    && checkouts.iter().all(|checkout| checkout.commit.is_none());
                if unfinished {
                    WorkspaceState::Creating
                } else {
                    WorkspaceState::Live
                }
            }
        };
        Ok(Self {
            version: stored.version,
            id: stored.id,
            state,
            name: stored.name,
            path: stored.path,
            checkouts,
            ports: stored.ports,
            pinned: stored.pinned,
            reclaimed: stored.reclaimed,
            board_mounts: stored.board_mounts,
        })
    }
}
