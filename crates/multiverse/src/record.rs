//! The record of a workspace, which the state store keeps as one JSON file
//! for each workspace.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phase::WorkspaceId;
use phase::random::RANDOM_DEVICE;
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::host::{Host, HostName, ManifestNames};
use crate::name::WorkspaceName;

use stored::{StoredWorkspace, mismatched};

mod agents;
mod checkout;
mod host_data;
mod state;
mod stored;
#[cfg(test)]
mod tests;

pub use agents::{AGENTS_FILE, agents_text};
pub(crate) use agents::{branch_clause, earlier_agents_texts, started_from};
pub use checkout::{BackendKind, Checkout, Made};
pub use host_data::{
    HostData, HostKey, MOST_HOST_DATA_BYTES, MOST_HOST_KEY_BYTES, MOST_HOST_VALUES,
};
pub use state::{WorkspaceKind, WorkspaceState};
pub use stored::{
    CLONE_RECORD_VERSION, HOST_RECORD_VERSION, ID_RECORD_VERSION, MULTI_CHECKOUT_RECORD_VERSION,
    RECORD_VERSION, WORKTREE_RECORD_VERSION,
};

/// The record of one workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StoredWorkspace")]
#[non_exhaustive]
pub struct Workspace {
    /// The version of the record form, which is [`RECORD_VERSION`].
    pub version: u32,
    /// How the workspace's checkouts are made. A record without a `kind`
    /// reads as [`WorkspaceKind::Worktree`], and a worktree record leaves it
    /// out.
    #[serde(default, skip_serializing_if = "WorkspaceKind::is_worktree")]
    pub kind: WorkspaceKind,
    /// The workspace's stable id: 32 lowercase hex digits, which mxv mints
    /// when it creates the workspace and never changes, even when the
    /// workspace moves. It labels the workspace's docker objects and names
    /// its run record. A record that an earlier version wrote has none, and
    /// gets one the first time mxv writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<WorkspaceId>,
    /// Where the workspace is in its life. Only [`crate::Store::advance`]
    /// changes it once the record exists. A record without a state, which
    /// an older mxv wrote, reads as [`WorkspaceState::Creating`] when it is
    /// a workspace of clones whose checkouts all lack a commit, and as
    /// [`WorkspaceState::Live`] otherwise.
    state: WorkspaceState,
    /// The workspace's name.
    pub name: WorkspaceName,
    /// The workspace's directory, which holds its `AGENTS.md` and one
    /// directory for each checkout.
    pub path: PathBuf,
    /// The workspace's checkouts, one for each repository, in the order
    /// that `mxv new` and `mxv add` made them.
    pub checkouts: Vec<Checkout>,
    /// The host port that the workspace holds for each named port of its
    /// manifest. The first `mxv up` allocates them, and every later one
    /// reuses them. A record without ports leaves the key out, and a
    /// record that an earlier version wrote reads as holding none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<String, u16>,
    /// Whether `mxv pin` keeps `mxv reclaim` from stopping the workspace.
    /// An unpinned record leaves the key out. An older mxv that rewrites
    /// the record drops the key, which unpins the workspace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// What `mxv reclaim` stopped, until the next `mxv up` or `mxv down`,
    /// or `None`. A record without the mark leaves the key out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaimed: Option<Reclaimed>,
    /// The board mounts that `mxv new --board-mount` registered for the
    /// workspace, which `mxv sweep` advances once the workspace's change
    /// has merged. A record without mounts leaves the key out, and an older
    /// mxv that rewrites the record drops the key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub board_mounts: Vec<BoardMount>,
    /// The data of the host profile that owns the workspace, or `None` for
    /// a workspace that no host claims, as every workspace of mxv is. A
    /// record without it leaves the key out and keeps its version; a
    /// record with it has [`HOST_RECORD_VERSION`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostData>,
    /// The names of the host whose manifest files the workspace reads,
    /// which the record never stores. A record reads with mxv's names, and
    /// [`Store::with_host`](crate::Store::with_host) gives it another
    /// host's.
    #[serde(skip)]
    pub(crate) names: ManifestNames,
}

/// A mount of a board that follows the repository whose workspace this
/// is, such as the mount `/repos/multiverse` of the board in `~/Code/board`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BoardMount {
    /// The directory of the board that holds the mount.
    pub board: PathBuf,
    /// The mount's path in the board, such as `/repos/multiverse`.
    pub path: String,
}

impl BoardMount {
    /// Returns the mount at `path` of the board in `board`.
    #[must_use]
    pub const fn new(board: PathBuf, path: String) -> Self {
        Self { board, path }
    }
}

/// The mark that `mxv reclaim` leaves on a workspace that it stopped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Reclaimed {
    /// The processes and containers that ran when reclaim stopped them,
    /// which `mxv up` without names starts again.
    pub processes: Vec<String>,
}

impl Reclaimed {
    /// Returns the mark of a reclaim that stopped `processes`.
    #[must_use]
    pub const fn new(processes: Vec<String>) -> Self {
        Self { processes }
    }

    /// Returns the mark that is left once `mxv up`, `restart` or `down`
    /// has started or stopped the processes `names`, or every process when
    /// `names` is empty: the processes that are still to start, or `None`
    /// when none is.
    #[must_use]
    pub fn without(&self, names: &[String]) -> Option<Self> {
        if names.is_empty() {
            return None;
        }
        let processes: Vec<String> = self
            .processes
            .iter()
            .filter(|process| !names.contains(process))
            .cloned()
            .collect();
        (!processes.is_empty()).then_some(Self { processes })
    }
}

impl Workspace {
    /// Returns the record of a workspace of clones named `name` in the
    /// directory `path` with `checkouts`, in the state
    /// [`WorkspaceState::Creating`], which `mxv new` writes before it makes
    /// the checkouts. Each checkout is a [`Made::Clone`]. A workspace of
    /// worktrees passes [`Made::Worktree`] checkouts and calls
    /// [`Workspace::of_worktrees`]. The store reads a record whose
    /// checkouts do not match its kind as corrupt.
    #[must_use]
    pub const fn new(name: WorkspaceName, path: PathBuf, checkouts: Vec<Checkout>) -> Self {
        Self {
            version: CLONE_RECORD_VERSION,
            kind: WorkspaceKind::Clone,
            id: None,
            state: WorkspaceState::Creating,
            name,
            path,
            checkouts,
            ports: BTreeMap::new(),
            pinned: false,
            reclaimed: None,
            board_mounts: Vec::new(),
            host: None,
            names: ManifestNames::MXV,
        }
    }

    /// Returns the name of the host profile that owns the workspace, or
    /// `None` when no host claims it.
    #[must_use]
    pub fn owner(&self) -> Option<&HostName> {
        self.host.as_ref().map(|data| &data.profile)
    }

    /// Returns the record with `host`'s names, so its manifest methods,
    /// such as [`Workspace::manifest`], read `host`'s manifest file and
    /// refuse the unit names that `host` keeps. The record's stored form
    /// does not change.
    #[must_use]
    pub(crate) fn with_host(mut self, host: &Host) -> Self {
        self.names = host.manifest_names();
        self
    }

    /// Returns the record as one of a workspace of git worktrees, with the
    /// version that such a record has: [`WORKTREE_RECORD_VERSION`], or
    /// [`ID_RECORD_VERSION`] once it holds a stable id.
    #[must_use]
    pub const fn of_worktrees(mut self) -> Self {
        self.version = if self.id.is_some() {
            ID_RECORD_VERSION
        } else {
            WORKTREE_RECORD_VERSION
        };
        self.kind = WorkspaceKind::Worktree;
        self
    }

    /// Gives the workspace a new stable id when its record has none, and
    /// reports whether it did. An id that the record holds is never
    /// changed. A record that holds an id has at least
    /// [`ID_RECORD_VERSION`], and a record with more than one checkout has
    /// [`MULTI_CHECKOUT_RECORD_VERSION`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the operating system's
    /// random number generator, [`RANDOM_DEVICE`], cannot be read.
    pub fn ensure_id(&mut self) -> Result<bool, Error> {
        let minted = if self.id.is_some() {
            false
        } else {
            let id = WorkspaceId::mint().map_err(|source| Error::StateUnreadable {
                path: PathBuf::from(RANDOM_DEVICE),
                source,
            })?;
            self.id = Some(id);
            true
        };
        self.raise_version();
        Ok(minted)
    }

    /// Raises the record's version to the lowest one that its form needs:
    /// [`ID_RECORD_VERSION`] when it holds a stable id, and
    /// [`MULTI_CHECKOUT_RECORD_VERSION`] when it has more than one
    /// checkout, and [`HOST_RECORD_VERSION`] when it holds a host's data. A
    /// record without an id stays below [`ID_RECORD_VERSION`] unless it has
    /// several checkouts or host data.
    pub(crate) fn raise_version(&mut self) {
        if self.host.is_some() {
            self.version = self.version.max(HOST_RECORD_VERSION);
        }
        if self.id.is_some() {
            self.version = self.version.max(ID_RECORD_VERSION);
        }
        if self.checkouts.len() > 1 {
            self.version = self.version.max(MULTI_CHECKOUT_RECORD_VERSION);
        }
    }

    /// Checks that every checkout is made the way the workspace's kind
    /// says, as reading the record does, so the store writes no record
    /// that it would then read as corrupt.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MismatchedCheckout`] with the first checkout that
    /// does not match.
    pub(crate) fn check_checkouts(&self) -> Result<(), Error> {
        match mismatched(self.kind, &self.checkouts) {
            Some(checkout) => Err(Error::MismatchedCheckout {
                name: self.name.clone(),
                folder: checkout.name.clone(),
            }),
            None => Ok(()),
        }
    }

    /// Returns where the workspace is in its life.
    #[must_use]
    pub fn state(&self) -> WorkspaceState {
        self.state.clone()
    }

    /// Sets the state that the record holds, for [`crate::Store::advance`]
    /// and [`crate::Store::repoint`].
    pub(crate) fn set_state(&mut self, state: WorkspaceState) {
        self.state = state;
    }

    /// Returns the record in the state [`WorkspaceState::Live`], for
    /// `mxv restore`, which writes the record only once every checkout is
    /// in place.
    #[must_use]
    pub(crate) fn finished(mut self) -> Self {
        self.state = WorkspaceState::Live;
        self
    }

    /// Returns the path of the workspace's `AGENTS.md`.
    #[must_use]
    pub fn agents_file(&self) -> PathBuf {
        self.path.join(AGENTS_FILE)
    }

    /// Returns the first checkout of a workspace of clones that has no
    /// commit, which an `add` or a `new` that stopped partway left
    /// unfinished, or `None`. While one exists, the record names a
    /// checkout that may be missing or partial, so the commands that act
    /// on the manifest refuse until the `add` that left it resumes.
    #[must_use]
    pub fn unfinished_checkout(&self) -> Option<&Checkout> {
        self.checkouts
            .iter()
            .find(|checkout| self.is_unfinished(checkout))
    }

    /// Reports whether `checkout`, one of the workspace's, is unfinished,
    /// as [`Workspace::unfinished_checkout`] describes.
    #[must_use]
    pub fn is_unfinished(&self, checkout: &Checkout) -> bool {
        self.kind == WorkspaceKind::Clone && checkout.commit.is_none()
    }

    /// Reports whether a checkout's directory is the workspace manifest's
    /// path, [`Workspace::manifest_file`], or holds it, as in an old record
    /// whose checkout is the workspace's directory itself. The repository
    /// then writes that file, so mxv reads no workspace manifest for the
    /// workspace. It compares the paths as the record writes them, and
    /// again once symbolic links are resolved, when the directories exist.
    #[must_use]
    pub fn checkout_holds_manifest_file(&self) -> bool {
        let file = self.manifest_file();
        let resolved = self
            .path
            .canonicalize()
            .ok()
            .map(|dir| dir.join(&*self.names.file));
        self.checkouts.iter().any(|checkout| {
            file.starts_with(&checkout.path)
                || resolved.as_ref().is_some_and(|file| {
                    checkout
                        .path
                        .canonicalize()
                        .is_ok_and(|path| file.starts_with(path))
                })
        })
    }
}
