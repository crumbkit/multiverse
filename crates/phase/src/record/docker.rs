//! The Docker calls that `sweep` makes, behind a trait. The container
//! module's `DockerCli` runs `docker`, and tests supply a fake.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::engine::container::{ContainerState, Identity};
use crate::record::DockerName;

mod error;
mod failure;
mod id;

pub(crate) use error::said;
pub use error::{
    DockerCause, DockerContext, DockerError, ForeignObject, MOST_DOCKER_MESSAGE_BYTES,
};
pub use failure::DockerFailure;
pub(crate) use id::DockerId;

/// A kind of Docker object that the run record names, and that a
/// [`DockerError`] about a foreign object names. In JSON a kind is its name
/// in snake case, such as `"volume"`, and a name that this version does not
/// know reads as [`DockerKind::Unknown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DockerKind {
    /// A container.
    Container,
    /// A network.
    Network,
    /// A volume.
    Volume,
    /// A kind that this version of phase does not know, read from JSON
    /// that a newer phase wrote. phase never gives it to an object.
    /// Serializing it again writes `"unknown"`, so the kind's original name
    /// is not kept.
    #[serde(other)]
    Unknown,
}

/// A Docker object that the run record names: by its id once phase has
/// recorded one, and otherwise by the name that phase gave it and the
/// labels that phase put on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DockerObject<'r> {
    /// The workspace whose stable id and run-record path phase put in the
    /// object's workspace and run-record labels.
    pub(crate) identity: &'r Identity,
    /// The object's kind.
    pub(crate) kind: DockerKind,
    /// The name that phase gave the object.
    pub(crate) name: &'r DockerName,
    /// The object's recorded id. A volume has none, because its name
    /// identifies it.
    pub(crate) id: Option<&'r DockerId>,
}

/// The Docker calls of `sweep`. Each call fails with
/// [`DockerFailure::Unavailable`] when Docker does not answer, and never
/// reports an object as gone because Docker did not answer.
///
/// Only Docker's daemon can say that an object does not exist. A call
/// treats an object as gone only when the daemon itself answered that it
/// does not have it, such as `Error response from daemon: No such
/// container`. Every other failure is an error: an unknown Docker
/// context, a daemon that does not answer and a missing `docker` program
/// all fail with [`DockerFailure::Unavailable`].
pub(crate) trait Docker {
    /// Returns the id of `object` when it exists, or `None` when the
    /// daemon answered that it does not exist or that it exists without
    /// this workspace's labels. An object with a recorded id matches by
    /// that id. An object
    /// without one matches by its name, and only when it also carries
    /// phase's workspace label with `object.workspace`, so an object of
    /// another workspace or program that has the same name is never
    /// matched. A volume's id is its name.
    ///
    /// # Errors
    ///
    /// Returns [`DockerFailure::Unavailable`] when Docker does not answer,
    /// including when its context is unknown or its program is missing.
    fn find(&self, object: &DockerObject<'_>) -> Result<Option<DockerId>, DockerError>;

    /// Reports whether any container has the name of the container
    /// `object`, whatever its labels say. Docker gives a name to one
    /// container at a time, so while another program's container holds the
    /// name, Docker creates none under it for phase.
    ///
    /// # Errors
    ///
    /// Returns [`DockerFailure::Unavailable`] when Docker does not answer.
    fn name_taken(&self, object: &DockerObject<'_>) -> Result<bool, DockerError>;

    /// Returns the state of the container `object` and how many times
    /// Docker has restarted it, matched as [`Docker::find`] matches it, or
    /// `None` when the daemon answered that it does not exist or that it
    /// exists without this workspace's labels. `status` calls it, so a
    /// container's state comes from Docker and never from the record
    /// alone.
    ///
    /// # Errors
    ///
    /// Returns [`DockerFailure::Unavailable`] when Docker does not answer.
    fn container_seen(
        &self,
        object: &DockerObject<'_>,
    ) -> Result<Option<SeenContainer>, DockerError>;

    /// Removes the object whose id is `id`. A running container
    /// is stopped first, and is killed when it has not stopped after
    /// `wait`. An object that the daemon answers it does not have counts
    /// as removed.
    ///
    /// # Errors
    ///
    /// Returns [`DockerFailure::Unavailable`] when Docker does not answer,
    /// including when its context is unknown or its program is missing,
    /// and [`DockerFailure::Refused`] when it answers and refuses.
    fn remove(&self, id: &DockerId, wait: Duration) -> Result<(), DockerError>;

    /// Removes every volume-owner helper of the workspace `identity`: a
    /// short-lived container that phase labels with the workspace, its run
    /// record and the `volume-owner` role, which a run that ended early
    /// left behind. The run record does not name such a helper, so `sweep`
    /// finds it by its labels, and never by its name alone. A helper that
    /// names another run record is left alone.
    ///
    /// # Errors
    ///
    /// Returns [`DockerFailure::Unavailable`] when Docker does not answer,
    /// and [`DockerFailure::Refused`] when it answers and refuses.
    fn remove_volume_helpers(&self, identity: &Identity) -> Result<(), DockerError>;
}

/// What Docker reports of a container: its state, how many times Docker
/// has restarted it under its restart policy, and when Docker last started
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeenContainer {
    /// The container's state.
    pub(crate) state: ContainerState,
    /// How many times Docker has restarted the container under its restart
    /// policy, or `None` when phase cannot read the count. A `docker
    /// restart` and a start after a stop do not add to it.
    pub(crate) restarts: Option<u32>,
    /// When Docker last started the container, exactly as it printed
    /// `State.StartedAt`, or `None` when it printed nothing. Every start
    /// changes it, including one that phase did not ask for.
    pub(crate) started_at: Option<String>,
}

impl SeenContainer {
    /// Returns a container in `state` that Docker has restarted `restarts`
    /// times and last started at `started_at`.
    pub(crate) const fn new(
        state: ContainerState,
        restarts: Option<u32>,
        started_at: Option<String>,
    ) -> Self {
        Self {
            state,
            restarts,
            started_at,
        }
    }
}
