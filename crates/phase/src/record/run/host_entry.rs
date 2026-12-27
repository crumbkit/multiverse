//! The entry of a host process or its keeper in the run record: which process
//! it is, how phase launched it, when it was ready and how it ended.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{EntryState, PlanHash, ValuesDigest};
use crate::name::{AppName, PortName, ProcessName};
use crate::plan::restart::{Restart, Stop};
use crate::record::ContainerId;
use crate::sandbox::Sandboxing;

/// The port that a host process listens on, by its app port's name and the
/// host port that the plan gave it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Listen {
    /// The app port's name.
    pub(crate) name: PortName,
    /// The host port.
    pub(crate) port: u16,
}

/// A keeper or a host process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HostEntry {
    /// The app.
    pub(crate) app: AppName,
    /// The process, or for a keeper, the process it keeps.
    pub(crate) process: ProcessName,
    /// Where the process is in its life.
    pub(crate) state: EntryState,
    /// The process, once it has started.
    pub(crate) host: Option<HostProcess>,
    /// How many times the keeper has restarted the process since phase
    /// started it, which `status` shows. It is 0 for a keeper, and a
    /// record that lacks it reads as 0.
    #[serde(default)]
    pub(crate) restarts: u32,
    /// How phase stops the process, so `down` needs no plan. It is `None`
    /// for a keeper, and a process that lacks it stops with the default
    /// [`Stop`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stop: Option<Stop>,
    /// The port that the process listens on, or `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) listen: Option<Listen>,
    /// The hash of the plan that phase last started the process from. It
    /// is `None` for a keeper and for a process that phase has not started
    /// yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plan_hash: Option<PlanHash>,
    /// The hash of what phase last launched the process from: its own
    /// part of the plan, which `AppPlan::process_digest` gives, and for a
    /// sandboxed process the sandbox that phase built for it, apart from
    /// the grants that come from the inherited `PATH`. A later `up`
    /// restarts a running process whose hash changed. It holds no
    /// environment value. It is `None` for a keeper, for a process that
    /// phase has not started yet, and in a record before `phase/run/v6`,
    /// which a later `up` reads as a change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) part_hash: Option<PlanHash>,
    /// The keyed digest of the values that phase last launched the process
    /// with, of the variables that its plan names as compared, under the
    /// key in phase's state directory. A later `up` restarts a running
    /// process whose digest changed. It covers no secret. It is `None` for
    /// a keeper, for a oneshot, for a process that phase has not started
    /// yet or that compares no value, for one whose environment cannot
    /// write a value, and in a record before `phase/run/v8`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) values: Option<ValuesDigest>,
    /// How the process last ended, or `None` when it has not ended since
    /// phase last started it. A keeper's restart keeps it, so `status`
    /// shows the last crash of a process that restarts, and phase's own
    /// start clears it. It is `None` for a keeper, and a record that lacks
    /// it reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended: Option<Ended>,
    /// The restart policy that phase last started the process with, so
    /// `status` tells whether the keeper restarts a process that ended. It
    /// is `None` for a keeper, for a process that phase has not started
    /// yet, and in a `phase/run/v1` record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) restart: Option<Restart>,
    /// When phase last observed the process ready since its last start,
    /// or `None` when it has not. phase's own start and a keeper's restart
    /// clear it. A keeper records a restarted process that has no
    /// readiness probe ready once it outlasts its start grace. It is
    /// `None` for a keeper, and a record that lacks it, such as a
    /// `phase/run/v2` record, reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ready: Option<Ready>,
    /// How many bytes the process's log held when the process last started,
    /// so a later `up` that waits for a line of this start passes over the
    /// lines of earlier ones. phase's own start and a keeper's restart set
    /// it. It is `None` for a keeper, for a process that phase has not
    /// started yet, and in a record before `phase/run/v7`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) log_start: Option<u64>,
    /// How phase launched the process, under which sandbox or unsandboxed
    /// and why, which `status` shows. A keeper's restart runs under the
    /// same sandbox, so it keeps it. It is `None` for a keeper, for a
    /// process that phase has not started yet, and in a record that phase
    /// wrote before it recorded the sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox: Option<Sandboxing>,
    /// What phase launched a oneshot from: the hash of its part of the
    /// plan and the runs of what it depends on. phase's launch of the
    /// process sets it. It is `None` for a keeper, for a process that is
    /// not a oneshot, and in a record that phase wrote before it ran
    /// oneshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) oneshot: Option<OneshotLaunch>,
    /// The hash of the oneshot's part of the plan, from `oneshot`, once the
    /// oneshot has exited with status 0 since phase last launched it, or
    /// `None` when it has not. Whoever records that end sets it: `up` when
    /// it watched the exit, and the keeper when `up` gave up waiting first.
    /// phase's next launch of the process and a `down` that selects it
    /// clear it. A record that lacks it reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completed: Option<PlanHash>,
}

/// What phase launched a oneshot from, which decides whether a later `up`
/// runs it again. It holds no environment value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OneshotLaunch {
    /// The hash of the oneshot's part of the plan.
    pub(crate) plan_hash: PlanHash,
    /// The run of each process and container that the oneshot depends on,
    /// as phase saw them just before it launched the oneshot, or `None`
    /// when phase could not tell, such as when Docker did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) depends: Option<Vec<DependencyRun>>,
}

/// One run of a process or container that a oneshot depends on. Another
/// run of it, such as a new keeper or a container that Docker started
/// again, compares unequal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum DependencyRun {
    /// A host process, by its keeper and the process that the keeper
    /// runs. phase's own start of the process starts a new keeper, and the
    /// keeper's restart of a process that ended starts a new process.
    Host {
        /// The app.
        app: AppName,
        /// The process.
        process: ProcessName,
        /// The keeper.
        keeper: HostProcess,
        /// The process that the keeper runs.
        host: HostProcess,
    },
    /// A container, by its id and when Docker last started it, exactly as
    /// `docker container inspect` printed `State.StartedAt`.
    Container {
        /// The app.
        app: AppName,
        /// The process.
        process: ProcessName,
        /// The container's id.
        id: ContainerId,
        /// When Docker last started it.
        started_at: String,
    },
}

impl DependencyRun {
    /// Returns the app and process of the run, which order the runs that
    /// phase records.
    pub(crate) fn key(&self) -> (&AppName, &ProcessName, bool) {
        match self {
            Self::Host { app, process, .. } => (app, process, false),
            Self::Container { app, process, .. } => (app, process, true),
        }
    }
}

/// When phase observed a process ready: its readiness probe passed, or a
/// process without a probe was running. It holds no environment value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ready {
    /// When phase observed it, in milliseconds since the Unix epoch, by
    /// the host's clock.
    pub(crate) at_ms: u64,
    /// How many times the process had been restarted when phase observed
    /// it: by its keeper for a host process, and by Docker for a
    /// container. `status` counts a host process's readiness only while
    /// its keeper's count is the same, so a restart that the record did
    /// not hear of makes the process count as not ready.
    pub(crate) restarts: u32,
    /// When Docker last started a container that phase observed ready,
    /// exactly as `docker container inspect` printed its `State.StartedAt`,
    /// or `None` for a host process. Every start of the container changes
    /// it, including a restart under Docker's restart policy and one that
    /// phase did not ask for, so `status` counts a container's readiness
    /// only while Docker still reports this start. Comparing the two texts
    /// uses no clock, so a Docker clock that differs from the host's
    /// changes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) container_started_at: Option<String>,
}

impl Ready {
    /// Returns the readiness that phase observed at `at_ms` after
    /// `restarts` restarts.
    pub(crate) const fn new(at_ms: u64, restarts: u32) -> Self {
        Self {
            at_ms,
            restarts,
            container_started_at: None,
        }
    }

    /// Returns this readiness of a container whose last start Docker
    /// printed as `started_at`.
    #[must_use]
    pub(crate) fn with_container_start(mut self, started_at: String) -> Self {
        self.container_started_at = Some(started_at);
        self
    }

    /// Returns the readiness that phase observes now, after `restarts`
    /// restarts.
    pub(crate) fn now(restarts: u32) -> Self {
        let at_ms = crate::clock::wall_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        Self::new(at_ms, restarts)
    }
}

impl HostEntry {
    /// Reports whether phase observed the process ready since its keeper
    /// last restarted it.
    pub(crate) fn observed_ready(&self) -> bool {
        self.ready
            .as_ref()
            .is_some_and(|ready| ready.restarts == self.restarts)
    }

    /// Reports whether the entry may name a running process: phase has not
    /// checked that it is gone.
    pub(crate) fn live(&self) -> bool {
        self.state != EntryState::Stopped
    }
}

/// How a host process ended: its exit, and whether a stop request caused
/// the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ended {
    /// The process's exit status or the signal that ended it, or `None`
    /// when phase could not read it. A stop that phase began itself
    /// records `None`, because the keeper that reads the status leaves the
    /// record to that operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) exit: Option<Exit>,
    /// Whether a stop request caused the end: `down`, `restart`, `sweep`,
    /// or a `TERM` or `INT` that the keeper received.
    pub(crate) requested: bool,
}

impl Ended {
    /// Returns the end of a process that a stop request ended, with
    /// `exit`.
    pub(crate) const fn requested(exit: Option<Exit>) -> Self {
        Self {
            exit,
            requested: true,
        }
    }

    /// Returns the end of a process that ended by itself, with `exit`.
    pub(crate) const fn by_itself(exit: Option<Exit>) -> Self {
        Self {
            exit,
            requested: false,
        }
    }
}

/// How a process exited. In JSON it is `{"code": 3}` or `{"signal": 9}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Exit {
    /// The process exited with this status.
    Code(i32),
    /// This signal ended the process.
    Signal(i32),
}

impl Exit {
    /// Returns how a process with `status` exited, or `None` when the
    /// status holds neither a code nor a signal.
    pub(crate) fn of(status: std::process::ExitStatus) -> Option<Self> {
        use std::os::unix::process::ExitStatusExt as _;
        status
            .code()
            .map(Self::Code)
            .or_else(|| status.signal().map(Self::Signal))
    }

    /// Returns the exit status, or `None` when a signal ended the process.
    pub(crate) const fn code(self) -> Option<i32> {
        match self {
            Self::Code(code) => Some(code),
            Self::Signal(_) => None,
        }
    }

    /// Returns the signal that ended the process, or `None` when it exited.
    pub(crate) const fn signal(self) -> Option<i32> {
        match self {
            Self::Code(_) => None,
            Self::Signal(signal) => Some(signal),
        }
    }
}

/// A started host process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "HostFields")]
pub(crate) struct HostProcess {
    /// The process id, which is greater than 1.
    pub(crate) pid: u32,
    /// The start time that phase read when the process started, which
    /// [`fn@crate::record::process::start_time`] describes.
    pub(crate) started_at_us: u64,
    /// The id of the process's group, which is greater than 0.
    pub(crate) group: u32,
    /// The id of the boot in which the process started, on Linux, where
    /// the start time counts from the boot. It is `None` on macOS.
    pub(crate) boot_id: Option<String>,
}

/// The fields of a [`HostProcess`] as the record holds them, before phase
/// checks them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostFields {
    /// The process id.
    pid: u32,
    /// The start time.
    started_at_us: u64,
    /// The group id.
    group: u32,
    /// The boot id.
    boot_id: Option<String>,
}

/// The record names pid 0 or 1, or group 0, which phase never starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BadHostProcess;

impl fmt::Display for BadHostProcess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .write_str("a recorded process has a pid greater than 1 and a group greater than 0")
    }
}

impl TryFrom<HostFields> for HostProcess {
    type Error = BadHostProcess;

    fn try_from(fields: HostFields) -> Result<Self, BadHostProcess> {
        if fields.pid <= 1 || fields.group == 0 {
            return Err(BadHostProcess);
        }
        Ok(Self {
            pid: fields.pid,
            started_at_us: fields.started_at_us,
            group: fields.group,
            boot_id: fields.boot_id,
        })
    }
}
