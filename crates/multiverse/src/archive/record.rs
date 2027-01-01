//! The record of one archive.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use phase::WorkspaceId;
use phase::random::RANDOM_DEVICE;
use serde::{Deserialize, Serialize, Serializer};

use crate::archive::ignored::IgnoredEntry;
use crate::archive::root::RootEntry;
use crate::archive::{ARCHIVE_VERSION, RECORD_FILE};
use crate::clock;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::printable::in_quotes;
use crate::record::{Checkout, WORKSPACE_CLONE_KIND, Workspace};
use crate::workspaces::MadeSoFar;
use read::read_record;

mod archives;
mod half;
mod kept;
mod read;
mod wip_index;

pub use archives::{ArchiveRecords, Archives};
pub(crate) use kept::KeptRef;
pub use kept::{ArchivedCheckout, Kept, KeptStash, KeptWip};
pub(super) use wip_index::of_place;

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
    /// The record is written and the workspace is still being retired. The
    /// same `mxv archive` finishes it, from the workspace's record. Once
    /// that record is gone, nothing finishes it, because nothing says that
    /// every checkout was retired.
    Retiring,
    /// Every checkout is retired and the run is about to delete the
    /// workspace's record, or has deleted it. `mxv archive -w` finishes it
    /// once the record is gone.
    Retired,
    /// The workspace is gone, and `mxv restore` can rebuild it.
    Archived,
}

/// The record of one archive.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Archive {
    /// The version of the record form, which is [`ARCHIVE_VERSION`].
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
    /// The extra entries of the workspace's directory, parents before their
    /// children.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root: Vec<RootEntry>,
    /// The SHA-256 digest of the workspace manifest's bytes, or `None` when
    /// the workspace has no workspace manifest of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// The permission bits of the workspace manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_mode: Option<u32>,
    /// Each ignored file or link that the archive keeps in its private tar,
    /// in the order it was written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<IgnoredEntry>,
    /// What a restore of this archive has made so far, written before each
    /// step creates something, so a restore that died leaves the list of
    /// what to delete. It is absent unless a restore is running or died,
    /// and a finished restore deletes the archive with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restoring: Option<RestoreMark>,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    root: &'a Vec<RootEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: &'a Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest_mode: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ignored: &'a Vec<IgnoredEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restoring: &'a Option<RestoreMark>,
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
            root: &self.root,
            manifest: &self.manifest,
            manifest_mode: self.manifest_mode,
            ignored: &self.ignored,
            restoring: &self.restoring,
        }
        .serialize(serializer)
    }
}

/// What a restore wrote ahead of making it, so that
/// [`Workspaces::undo_stopped_restore`](crate::Workspaces) deletes what a
/// restore that died made. The mark may name something that the restore did
/// not get to make, and deleting such a thing is a no-op.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RestoreMark(pub(crate) MadeSoFar);

impl RestoreMark {
    /// Reports whether the restore made the workspace's directory, as
    /// opposed to being about to.
    #[must_use]
    pub const fn made_directory(&self) -> bool {
        self.0.directory
    }
}

impl Archive {
    /// Returns this archive under the name `to`, with the workspace's
    /// directory and each checkout's directory moved to the directory of
    /// that name beside the old one. It writes nothing. A finished archive
    /// stays finished. A repair renames another only when it counts as
    /// retired, so a record that an older multiverse wrote as retiring is
    /// renamed as retired, at this version, which keeps it retired once no
    /// other record names it.
    pub(crate) fn renamed(&self, to: &WorkspaceName) -> Self {
        let mut renamed = self.clone();
        if renamed.counts_as_retired() {
            renamed.state = ArchiveState::Retired;
        }
        renamed.version = ARCHIVE_VERSION;
        renamed.name = to.clone();
        if let Some(parent) = self.path.parent() {
            renamed.path = parent.join(to.as_str());
        }
        for checkout in &mut renamed.checkouts {
            checkout.path = renamed.path.join(&checkout.folder);
        }
        renamed
    }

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

    /// Reports whether the archive retired every checkout: it says
    /// [`ArchiveState::Retired`], or an older multiverse wrote it as
    /// [`ArchiveState::Retiring`]. A caller asks only where no workspace
    /// of the archive's identity exists, because only there does an older
    /// retiring record count as retired.
    #[must_use]
    pub fn counts_as_retired(&self) -> bool {
        match self.state {
            ArchiveState::Retired => true,
            ArchiveState::Retiring => self.is_older(),
            ArchiveState::Archived => false,
        }
    }

    /// Reports whether a checkout's commit exists on no remote.
    #[must_use]
    pub fn has_local_only_commits(&self) -> bool {
        self.checkouts
            .iter()
            .any(|checkout| !checkout.local_only.is_empty())
    }
}

/// Why a workspace record without a stable id keeps none when it is
/// written, as [`mint_held`] decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MintHeld {
    /// An older multiverse left a retiring archive of the name without a
    /// workspace id. The two records count as one workspace only while
    /// neither has an id, so a minted id would split them until
    /// `mxv archive` resumes and mints it itself.
    OlderRetiring,
    /// The archive record of the name cannot be read, so it may be such an
    /// archive.
    Unreadable,
}

/// Returns why the record of the workspace `name`, which holds no stable
/// id, must keep none when it is written, or `None` when it may get one.
/// `dir` is the directory of archives. Every failure to read the archive
/// record of the name, such as a corrupt, newer or mismatched record,
/// holds the mint too.
pub(crate) fn mint_held(dir: &Path, name: &WorkspaceName) -> Option<MintHeld> {
    match read_record(&dir.join(name.as_str()).join(RECORD_FILE)) {
        Ok(None) => None,
        Ok(Some(archive)) if archive.name != *name => Some(MintHeld::Unreadable),
        Ok(Some(archive)) => (archive.is_older()
            && archive.state == ArchiveState::Retiring
            && archive.workspace_id.is_none())
        .then_some(MintHeld::OlderRetiring),
        Err(_) => Some(MintHeld::Unreadable),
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
