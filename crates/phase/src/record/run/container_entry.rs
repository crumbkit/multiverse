//! The entries of a run's containers, networks and volumes in the run record.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{EntryState, PlanHash, Ready};
use crate::name::{AppName, ProcessName};
use crate::record::{BadHex, ContainerId, DockerName, hex_id};

/// A container process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContainerEntry {
    /// The app.
    pub(crate) app: AppName,
    /// The process, which is the Compose service.
    pub(crate) process: ProcessName,
    /// The name that phase gives the container, which finds it before its
    /// id is recorded.
    pub(crate) name: DockerName,
    /// Where the container is in its life.
    pub(crate) state: EntryState,
    /// The container's id, once it has started.
    pub(crate) id: Option<ContainerId>,
    /// The hash of the container's part of the plan that phase started it
    /// from, so a later `up` replaces a container whose part changed. phase
    /// writes it just before it asks Docker for the container, so an entry
    /// with a hash and no id is one that Docker may still be creating, as
    /// [`ContainerEntry::creation`] tells. An entry with an id and no hash
    /// names a container whose wait for readiness no `up` saw end. It is
    /// `None` before phase asks, and a record that lacks it reads as `None`,
    /// which no plan matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plan_hash: Option<PlanHash>,
    /// When phase last observed the container ready since it started it,
    /// or `None` when it has not. A record that lacks it, such as a
    /// `phase/run/v2` record, reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ready: Option<Ready>,
}

impl ContainerEntry {
    /// Writes the entry back to planned with no id, before phase starts its
    /// container again, so a record that names a stopped or replaced
    /// container never stands for the new one, and `sweep` finds the new
    /// one by its name. With `creating`, Docker may still be creating the
    /// container of an earlier start, and the entry keeps its hash, which
    /// says so.
    pub(crate) fn launching(&mut self, creating: bool) {
        self.state = EntryState::Planned;
        self.id = None;
        self.ready = None;
        if !creating {
            self.plan_hash = None;
        }
    }
}

/// A Docker network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NetworkEntry {
    /// The name that phase gives the network.
    pub(crate) name: DockerName,
    /// Where the network is in its life.
    pub(crate) state: EntryState,
    /// The network's id, once it exists.
    pub(crate) id: Option<NetworkId>,
}

/// A Docker volume, which Docker identifies by its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VolumeEntry {
    /// The volume's name.
    pub(crate) name: DockerName,
    /// How long the volume lives.
    pub(crate) lifetime: VolumeLifetime,
    /// Where the volume is in its life.
    pub(crate) state: EntryState,
    /// The owner that phase last gave the volume's root directory, or
    /// `None` when phase did not set it, as for a volume whose app keeps
    /// its owner or runs as root. It says which owner phase wanted and
    /// proves nothing about the owner the volume has now, so `up` checks
    /// the volume whatever it says. A record that a phase before this
    /// field wrote has no owner, and reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<VolumeOwner>,
}

/// The numeric owner of a volume's root directory: a uid, and a gid when
/// phase sets the group too. In JSON it is `"1000"` or `"1000:1000"`,
/// the form that `chown` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct VolumeOwner {
    /// The user id.
    pub(crate) uid: u32,
    /// The group id, or `None` to leave the group as it is.
    pub(crate) gid: Option<u32>,
}

impl VolumeOwner {
    /// Reports whether the owner is root: uid 0, with group 0 or no group.
    pub(crate) fn is_root(&self) -> bool {
        self.uid == 0 && self.gid.is_none_or(|gid| gid == 0)
    }
}

/// The id that the kernel's `chown` reads as -1, which leaves the owner
/// as it is, so a volume given to it would keep its old owner.
pub(crate) const UNCHANGED_ID: u32 = u32::MAX;

/// Returns `part` as a number when it is only ASCII digits that fit in 32
/// bits and it is not [`UNCHANGED_ID`]. Rust's own parse also takes a
/// leading `+`, which `chown` and a plan do not.
fn numeric_id(part: &str) -> Option<u32> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse().ok().filter(|id| *id != UNCHANGED_ID)
}

/// The text of an owner that is not a numeric `uid` or `uid:gid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BadOwner(pub(crate) String);

impl fmt::Display for BadOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} is not a numeric uid or uid:gid such as 999:999",
            crate::printable::in_quotes(&self.0)
        )
    }
}

impl std::str::FromStr for VolumeOwner {
    type Err = BadOwner;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || BadOwner(text.to_owned());
        match text.split_once(':') {
            Some((uid, gid)) => Ok(Self {
                uid: numeric_id(uid).ok_or_else(bad)?,
                gid: Some(numeric_id(gid).ok_or_else(bad)?),
            }),
            None => Ok(Self {
                uid: numeric_id(text).ok_or_else(bad)?,
                gid: None,
            }),
        }
    }
}

impl TryFrom<String> for VolumeOwner {
    type Error = BadOwner;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<VolumeOwner> for String {
    fn from(owner: VolumeOwner) -> Self {
        owner.to_string()
    }
}

impl fmt::Display for VolumeOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.uid)?;
        if let Some(gid) = self.gid {
            write!(formatter, ":{gid}")?;
        }
        Ok(())
    }
}

/// How long a volume lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum VolumeLifetime {
    /// The volume belongs to one run, and `sweep` removes it.
    Run,
    /// The volume holds data that outlives a run, such as a database's,
    /// and `sweep` leaves it. Only `reset` removes it.
    Workspace,
}

/// The immutable id of a Docker network: 64 lowercase hexadecimal digits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct NetworkId(String);

impl NetworkId {
    /// Returns the id as text.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for NetworkId {
    type Error = BadHex;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        hex_id(text).map(Self)
    }
}

impl From<NetworkId> for String {
    fn from(id: NetworkId) -> Self {
        id.0
    }
}
