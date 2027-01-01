//! The record of one archive.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use phase::WorkspaceId;
use phase::random::RANDOM_DEVICE;
use serde::{Deserialize, Serialize, Serializer};

use crate::clock;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::printable::in_quotes;
use crate::record::{Checkout, WORKSPACE_CLONE_KIND, Workspace};

mod archives;
mod kept;
pub(in crate::archive) mod manifest;
mod read;
mod wip_index;

pub use archives::{ArchiveRecords, Archives};
pub(crate) use kept::KeptRef;
pub use kept::{ArchivedCheckout, Kept, KeptStash, KeptWip};

/// The version of the archive record that an older multiverse wrote, which
/// had no [`ArchiveState::Retired`]. A record of this version or lower that
/// says [`ArchiveState::Retiring`] reads as retired where no workspace of
/// its identity exists.
pub const OLDER_ARCHIVE_VERSION: u32 = 2;

/// The id of an archive, which names its pins and its data directory: 32
/// lowercase hex digits, as [`WorkspaceId::mint`] makes them. Every way to
/// build one, including reading it from JSON, checks the digits, so the
/// directory and the references that it names stay below their parents.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ArchiveId(String);

impl ArchiveId {
    /// Returns a new id from the operating system's random number
    /// generator.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when [`RANDOM_DEVICE`] cannot be
    /// read.
    pub fn mint() -> Result<Self, Error> {
        let minted = WorkspaceId::mint().map_err(|source| Error::StateUnreadable {
            path: PathBuf::from(RANDOM_DEVICE),
            source,
        })?;
        Self::try_from(String::from(minted)).map_err(|text| Error::StateUnreadable {
            path: PathBuf::from(RANDOM_DEVICE),
            source: io::Error::other(format!(
                "the minted id {text} is not an archive id",
                text = in_quotes(&text)
            )),
        })
    }

    /// Returns the id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ArchiveId {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        if is_archive_id(&text) {
            Ok(Self(text))
        } else {
            Err(format!(
                "the archive id {text} is not 32 lowercase hex digits",
                text = in_quotes(&text)
            ))
        }
    }
}

impl From<ArchiveId> for String {
    fn from(id: ArchiveId) -> Self {
        id.0
    }
}

impl fmt::Display for ArchiveId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Whether an archive has finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveState {
    /// Legacy v1–v3 state written by an earlier version of mxv while retiring
    /// a workspace. Read-only for backward compatibility; `mxv restore`
    /// refuses it and `mxv remove --archived` deletes it.
    Retiring,
    /// Legacy v3 state written by an earlier version of mxv after retiring
    /// every checkout. Read-only for backward compatibility; `mxv restore`
    /// refuses it and `mxv remove --archived` deletes it.
    Retired,
    /// The workspace is durably archived, and `mxv restore` can rebuild it.
    Archived,
}

/// The record of one archive.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Archive {
    /// The version of the record form, which is [`crate::archive::ARCHIVE_VERSION`].
    pub version: u32,
    /// The archive's own id, which names its pins.
    pub id: ArchiveId,
    /// Whether the archive has finished.
    pub state: ArchiveState,
    /// When the archive started, in seconds since the Unix epoch.
    pub time: u64,
    /// The workspace's name.
    pub name: WorkspaceName,
    /// The workspace's stable id, which its docker volumes are labelled
    /// with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    /// The workspace's directory.
    pub path: PathBuf,
    /// The host port that the workspace held for each named port.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ports: BTreeMap<String, u16>,
    /// Whether `mxv pin` kept `mxv reclaim` from stopping the workspace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Whether any of the workspace's containers has run, so docker may
    /// hold volumes labelled with its stable id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub containers_ran: bool,
    /// The workspace's checkouts, in the record's order.
    pub checkouts: Vec<ArchivedCheckout>,
    /// Each thing that `--force` lost, with the checkout's folder in front.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<String>,
    /// The SHA-256 digest of the workspace manifest's bytes, or `None` when
    /// the workspace has no workspace manifest of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// The permission bits of the workspace manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_mode: Option<u32>,
}

/// Serialized form of [`Archive`] that keeps `"kind": "clone"` on disk for
/// compatibility with earlier versions.
#[derive(Serialize)]
struct WrittenArchive<'a> {
    version: u32,
    id: &'a ArchiveId,
    state: ArchiveState,
    time: u64,
    name: &'a WorkspaceName,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_id: &'a Option<WorkspaceId>,
    kind: &'static str,
    path: &'a PathBuf,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    ports: &'a BTreeMap<String, u16>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    containers_ran: bool,
    checkouts: &'a [ArchivedCheckout],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lost: &'a Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: &'a Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest_mode: Option<u32>,
}

impl Serialize for Archive {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        WrittenArchive {
            version: self.version,
            id: &self.id,
            state: self.state,
            time: self.time,
            name: &self.name,
            workspace_id: &self.workspace_id,
            kind: WORKSPACE_CLONE_KIND,
            path: &self.path,
            ports: &self.ports,
            pinned: self.pinned,
            containers_ran: self.containers_ran,
            checkouts: &self.checkouts,
            lost: &self.lost,
            manifest: &self.manifest,
            manifest_mode: self.manifest_mode,
        }
        .serialize(serializer)
    }
}

impl Archive {
    /// Returns the archive's checkouts as the checkouts of a workspace, each
    /// on its recorded branch, with no commit yet.
    pub(crate) fn workspace_checkouts(&self) -> Vec<Checkout> {
        self.checkouts
            .iter()
            .map(|archived| {
                Checkout::new(
                    archived.folder.clone(),
                    &archived.source,
                    archived.path.clone(),
                    archived.branch.clone(),
                    archived.base.clone(),
                    archived.mirror.clone(),
                )
            })
            .collect()
    }

    /// Returns the record of the workspace that the archive holds, with its
    /// stable id, ports and checkouts, in the state
    /// [`WorkspaceState::Creating`](crate::record::WorkspaceState::Creating),
    /// as [`Workspace::new`] returns it. `mxv restore` writes it as live
    /// only once every checkout is in place.
    #[must_use]
    pub fn workspace(&self) -> Workspace {
        let mut workspace = Workspace::new(
            self.name.clone(),
            self.path.clone(),
            self.workspace_checkouts(),
        );
        workspace.id.clone_from(&self.workspace_id);
        workspace.ports.clone_from(&self.ports);
        workspace.pinned = self.pinned;
        workspace.raise_version();
        workspace
    }

    /// Reports whether an older multiverse wrote the record, which had no
    /// [`ArchiveState::Retired`].
    #[must_use]
    pub const fn is_older(&self) -> bool {
        self.version <= OLDER_ARCHIVE_VERSION
    }

    /// Reports whether a checkout's commit exists on no remote.
    #[must_use]
    pub fn has_local_only_commits(&self) -> bool {
        self.checkouts
            .iter()
            .any(|checkout| !checkout.local_only.is_empty())
    }
}

/// Reports whether `id`, an archive id from a record, is 32 lowercase hex
/// digits, so that the data directory it names lies below the archives'
/// data directory.
fn is_archive_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Returns the seconds since the Unix epoch.
pub(super) fn now() -> u64 {
    clock::wall_now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
