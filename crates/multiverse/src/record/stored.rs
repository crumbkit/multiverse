//! The versions of the record form, and the reading of a stored record of
//! each version as a [`Workspace`].

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use phase::WorkspaceId;
use serde::Deserialize;

use super::{BoardMount, Checkout, HostData, Reclaimed, Workspace, WorkspaceKind, WorkspaceState};
use crate::host::ManifestNames;
use crate::name::WorkspaceName;
use crate::printable::in_quotes;

/// The highest version of the record form that this version of multiverse
/// reads. A record with a higher version is refused (DUR-3). Version 1 is
/// a workspace of git worktrees, which records without a `kind` are, and
/// its record keeps version 1 so that an older mxv still reads it.
/// Version 2 adds `kind`, so an older mxv refuses a workspace of clones
/// rather than treating its checkouts as worktrees. Version 3 adds the
/// stable `id`, and every record that holds one has at least version 3,
/// whatever its kind, so an older mxv refuses the record rather than
/// dropping the id when it rewrites it. Version 4 is a workspace with more
/// than one checkout, whose workspace manifest's paths are relative to the
/// workspace's directory, so an older mxv refuses it rather than reading
/// those paths relative to each checkout. Version 5 holds a host's data,
/// [`Workspace::host`], so an older mxv refuses the record rather than
/// dropping that data when it rewrites it. A record without host data keeps
/// the version that its other fields need.
pub const RECORD_VERSION: u32 = HOST_RECORD_VERSION;

/// The version of the record form of a workspace whose record holds a
/// host's data.
pub const HOST_RECORD_VERSION: u32 = 5;

/// The version of the record form of a workspace with more than one
/// checkout.
pub const MULTI_CHECKOUT_RECORD_VERSION: u32 = 4;

/// The version of the record form of a workspace with one checkout and a
/// stable id.
pub const ID_RECORD_VERSION: u32 = 3;

/// The version of the record form of a workspace of clones without a
/// stable id.
pub const CLONE_RECORD_VERSION: u32 = 2;

/// The version of the record form of a workspace of git worktrees.
pub const WORKTREE_RECORD_VERSION: u32 = 1;

/// A workspace record as the store reads it, whose state an older mxv may
/// have left out. [`Workspace`] reads through it.
#[derive(Deserialize)]
pub(super) struct StoredWorkspace {
    /// [`Workspace::version`].
    version: u32,
    /// [`Workspace::kind`].
    #[serde(default)]
    kind: WorkspaceKind,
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
    checkouts: Vec<Checkout>,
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
    /// [`Workspace::host`].
    #[serde(default)]
    host: Option<HostData>,
}

/// The checkout of a workspace record that is not made the way the
/// record's kind says: a clone without a mirror, or a worktree with one.
/// The store reads such a record as corrupt.
#[derive(Debug)]
pub(super) struct MismatchedCheckout {
    /// The checkout's folder.
    folder: String,
    /// The kind that the record names.
    kind: WorkspaceKind,
}

impl fmt::Display for MismatchedCheckout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            WorkspaceKind::Clone => write!(
                formatter,
                "the checkout {} of a workspace of clones names no mirror",
                in_quotes(&self.folder)
            ),
            WorkspaceKind::Worktree => write!(
                formatter,
                "the checkout {} of a workspace of worktrees names a mirror",
                in_quotes(&self.folder)
            ),
        }
    }
}

/// Returns the first of `checkouts` that is not made the way `kind` says,
/// or `None` when every one is. Reading a record and writing one both run
/// this check, so a record that the store wrote always reads back.
pub(super) fn mismatched(kind: WorkspaceKind, checkouts: &[Checkout]) -> Option<&Checkout> {
    checkouts
        .iter()
        .find(|checkout| checkout.made.kind() != kind)
}

impl TryFrom<StoredWorkspace> for Workspace {
    type Error = MismatchedCheckout;

    fn try_from(stored: StoredWorkspace) -> Result<Self, Self::Error> {
        if let Some(checkout) = mismatched(stored.kind, &stored.checkouts) {
            return Err(MismatchedCheckout {
                folder: checkout.name.clone(),
                kind: stored.kind,
            });
        }
        // An older mxv wrote no state. Its `mxv new` of clones wrote the
        // record before it cloned and gave each checkout its commit with
        // the last write, so only such a record whose checkouts all lack a
        // commit is one that `mxv new` did not finish. `retiring` is never
        // inferred.
        let state = stored.state.unwrap_or_else(|| {
            let unfinished = stored.kind == WorkspaceKind::Clone
                && !stored.checkouts.is_empty()
                && stored
                    .checkouts
                    .iter()
                    .all(|checkout| checkout.commit.is_none());
            if unfinished {
                WorkspaceState::Creating
            } else {
                WorkspaceState::Live
            }
        });
        Ok(Self {
            version: stored.version,
            kind: stored.kind,
            id: stored.id,
            state,
            name: stored.name,
            path: stored.path,
            checkouts: stored.checkouts,
            ports: stored.ports,
            pinned: stored.pinned,
            reclaimed: stored.reclaimed,
            board_mounts: stored.board_mounts,
            host: stored.host,
            names: ManifestNames::MXV,
        })
    }
}
