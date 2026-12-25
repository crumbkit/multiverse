//! What a status and a stop report of a workspace's processes and
//! containers. `up_outcome` holds what a start reports.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::ProcessNote;

/// Why mxv does not know the exit code of a process that exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExitReason {
    /// phase recorded no end for the process. Its keeper ended before it
    /// recorded how the process ended, as when something killed the keeper
    /// or the machine restarted.
    Unrecorded,
}

impl ExitReason {
    /// Returns the reason as a sentence that a row prints.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Unrecorded => {
                "the process ended while phase was not watching it, so nothing recorded its exit code"
            }
        }
    }
}

/// The state of one process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    /// The process or container runs.
    Running {
        /// The process id of a process, which is also its process group's
        /// id, or `None` for a container.
        pid: Option<u32>,
    },
    /// The process ended on its own, or something other than `mxv down`
    /// stopped it.
    Exited {
        /// Its exit code, or `None` when a signal ended a process. A
        /// container's code is the one docker reports.
        code: Option<i32>,
        /// The signal that ended a process, when the shell recorded one. The shell
        /// records a program that a signal ended as code 128 plus the
        /// signal's number, so a code from 129 to 192 reads as that signal.
        signal: Option<i32>,
        /// Why mxv does not know the exit code, or `None` when it knows it
        /// or a signal ended the process.
        reason: Option<ExitReason>,
    },
    /// docker created the container and has not started it, such as when
    /// `docker compose up` stopped between creating and starting it.
    Created,
    /// The process has not started since the last `mxv down`, or never.
    Stopped,
    /// phase started the process and it has not passed its readiness check
    /// yet, or its keeper runs and has not started it yet.
    Starting {
        /// The process id of a process, or `None` for a container or a
        /// process that its keeper has not started.
        pid: Option<u32>,
    },
    /// phase sent the stop signal and the process has not exited yet.
    Stopping {
        /// The process id of a process, or `None` for a container.
        pid: Option<u32>,
    },
    /// docker is restarting the container under its restart policy.
    Restarting,
    /// phase cannot tell what the unit is doing, such as when docker
    /// does not answer, and leaves it alone.
    Unknown {
        /// Why phase cannot tell, in a sentence.
        reason: &'static str,
    },
}

impl ProcessState {
    /// Reports whether a process in this state may run, which includes a
    /// process whose state phase cannot tell.
    #[must_use]
    pub const fn may_run(self) -> bool {
        !matches!(self, Self::Stopped | Self::Exited { .. } | Self::Created)
    }
}

/// Whether a name of the manifest is a process or a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A process that mxv starts on the host.
    Process,
    /// A container that mxv runs with docker.
    Container,
}

/// The host processes and containers of a workspace that may run, as
/// [`Runs::footprint`](crate::Runs::footprint) finds them, whose memory a reclaim measures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Footprint {
    /// The process id of each host process, which is also its process
    /// group's id.
    pub pids: Vec<u32>,
    /// The docker id of each container.
    pub containers: Vec<String>,
}

/// One process or container of a workspace and its state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessStatus {
    /// The process's or container's name.
    pub name: String,
    /// Whether it is a process or a container.
    pub kind: Kind,
    /// Its state.
    pub state: ProcessState,
    /// The host ports it receives, by variable name.
    pub ports: BTreeMap<String, u16>,
    /// Its log file, or `None` for a container that phase runs, whose log
    /// comes from `docker logs`.
    pub log: Option<PathBuf>,
    /// Whether phase has seen the process ready since it last started:
    /// `Some(true)` once its readiness check passed, or once a process
    /// without one outlasted its start grace, and `Some(false)` while it
    /// runs and phase has not seen it ready, such as after its keeper or
    /// docker restarted it. It is `None` when it does not run.
    pub ready: Option<bool>,
    /// Whether phase runs a host process under its sandbox, as phase
    /// describes it, such as `unsandboxed (its app declares no
    /// permissions)`, or `None` for a container and for a process that
    /// phase does not run.
    pub sandbox: Option<String>,
    /// What `up` and `restart` found about the process beside its state,
    /// such as secret files that `up` rewrote or kept. Every other command
    /// leaves it empty.
    pub notes: Vec<ProcessNote>,
}

/// A volume of a container of a workspace's one checkout that holds data
/// under its name without a prefix, which adding a second checkout would
/// leave behind, because the container then mounts the volume under its
/// prefixed name. [`Runs::renamed_volumes`](crate::Runs::renamed_volumes) returns them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RenamedVolume {
    /// The volume's name in the checkout's `mxv.toml`, such as `data`.
    pub volume: String,
    /// The docker volume that holds the data now.
    pub old: String,
    /// The docker volume that phase mounts once the workspace has several
    /// checkouts.
    pub new: String,
    /// The labels, as `name=value`, that the new volume needs, so that a
    /// volume created with them is the one phase mounts.
    pub labels: Vec<String>,
}

/// The outcome of [`Runs::down`](crate::Runs::down).
#[derive(Debug)]
pub enum DownOutcome {
    /// One result for each selected process, in the reverse of their start
    /// order.
    Down(Vec<DownResult>),
    /// Neither the manifest nor a run record knows a process with the
    /// name.
    UnknownProcess(String),
}

/// What [`Runs::down`](crate::Runs::down) did to one selected unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownResult {
    /// The unit stopped, or was not running.
    Stopped(ProcessStatus),
    /// The unit's process group outlived SIGKILL, or `down` could not prove
    /// it its own.
    Unstoppable(Unstoppable),
    /// `down` kept the unit running, because a running unit that `down`
    /// does not stop depends on it.
    StillNeeded(StillNeeded),
}

/// Whether [`Runs::down`](crate::Runs::down) keeps a named unit that a running unit outside the
/// stopped set depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needed {
    /// Keep it, and report it as [`DownResult::StillNeeded`]. `mxv down`
    /// passes it.
    Keep,
    /// Stop it anyway, as a restart, a removal and a reclaim do.
    Stop,
}

/// A unit that `down` kept running, and the running units that need it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StillNeeded {
    /// The unit.
    pub unit: String,
    /// The running units outside the stopped set that depend on it,
    /// directly or through other units, in name order.
    pub by: Vec<String>,
    /// Those of `by` whose state phase cannot tell, which `down` counts as
    /// running.
    pub unknown: Vec<String>,
}

/// A process whose group outlived SIGKILL and phase's kill wait, or whose
/// group `down` left alone because it could not prove the group its own.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unstoppable {
    /// The process.
    pub process: String,
    /// Its process group's id.
    pub pid: u32,
    /// Whether `down` left the group without signalling it, because the
    /// process that led it has ended and nothing proves that the members
    /// left in the group are the ones `up` started.
    pub unverified: bool,
}
