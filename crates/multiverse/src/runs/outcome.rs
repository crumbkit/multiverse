//! What status, start (`up`), and stop (`down`) report of a workspace's
//! processes, along with the notes placed beside a process's state.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use phase::StartedBy;

use crate::phase_plan::secrets::SecretFailure;
use crate::service::Extension;

/// The most lines of a unit's log that a failed start quotes, its last ones.
pub(super) const QUOTED_LINES: usize = 5;

/// Something that `up` or `restart` found about a process beside its
/// state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessNote {
    /// `up` restarted a running host process because its part of the plan
    /// changed since phase started it, because the value of a variable that
    /// mxv sets for it changed, such as one of the manifest's `env`, or
    /// because its run record does not say which part of the plan or which
    /// values it started with.
    PlanChanged {
        /// phase's sentence, which names the app, the process and why, such
        /// as `restarted api/main because its part of the plan changed`.
        message: String,
    },
    /// `up` or `restart` left a provided variable of the process's starmap
    /// file unset, because the variable is optional and its bind names a
    /// checkout that the workspace does not have.
    ProvidedSkipped {
        /// The variable, such as `CATALOGUE_URL`.
        variable: String,
        /// The checkout that the bind names, such as `catalogue`.
        checkout: String,
        /// mxv's sentence, which names the variable and the checkout.
        message: String,
    },
    /// `up` or `restart` gave a secret variable its default or left it
    /// unset, because its secret could not be read, or ignored the source
    /// table that names it, because the starmap file keeps no secret there.
    SecretDefaulted {
        /// The variable, such as `CLIENT_SECRET`.
        variable: String,
        /// mxv's sentence, which names the variable, the store or the
        /// reference, and why, and holds no value.
        message: String,
    },
    /// `up` or `restart` did not start the unit, because a unit it
    /// depends on did not start for want of a secret.
    NotStarted {
        /// The unit it depends on, which did not start.
        needs: String,
        /// mxv's sentence, which names that unit.
        message: String,
    },
    /// `up` or `restart` started the unit, then failed or was cancelled,
    /// and could not stop the unit again, so it may still run until
    /// `mxv down` stops it.
    NotStopped {
        /// The unit.
        unit: String,
        /// mxv's sentence, which names the unit, phase's reason and the
        /// command that stops it.
        message: String,
    },
    /// `up` or `restart` started the unit with the credentials of an AWS
    /// profile that it read before the builds, because the profile did not give
    /// them again after a build ran, so they may have expired.
    CredentialsKept {
        /// The profile, such as `deploy`.
        profile: String,
        /// mxv's sentence, which names the unit, the profile and its sign-in,
        /// and holds no value and no text of `aws`.
        message: String,
    },
    /// `up` of a service left out the backend of another one, because this
    /// machine cannot start it, such as when its program is not on `PATH`.
    ServiceLeftOut {
        /// mxv's sentence, which names the backend's app and why.
        message: String,
    },
    /// The plan of a task or of a command with no unit left out the host
    /// process, because its starmap file or a bind in it is refused. A plan
    /// that starts processes refuses it instead.
    ProcessLeftOut {
        /// mxv's sentence, which names the command that prints the refusal and
        /// holds nothing of the starmap file.
        message: String,
    },
    /// The host's PostgreSQL has an extension that a postgres service names in
    /// a version with a known fault. `up` puts it on the server's status each
    /// time it covers the service, also when the server runs already.
    ExtensionOutdated {
        /// The extension.
        extension: Extension,
        /// mxv's sentences, which name the installed version, the PostgreSQL,
        /// the fault, the version that fixes it and what to run.
        message: String,
    },
}

impl ProcessNote {
    /// Returns the note's sentence, which phase writes for each note but
    /// [`ProcessNote::ProvidedSkipped`], [`ProcessNote::ServiceLeftOut`],
    /// [`ProcessNote::ProcessLeftOut`] and [`ProcessNote::ExtensionOutdated`],
    /// whose sentences mxv writes.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::PlanChanged { message }
            | Self::ProvidedSkipped { message, .. }
            | Self::SecretDefaulted { message, .. }
            | Self::NotStarted { message, .. }
            | Self::NotStopped { message, .. }
            | Self::CredentialsKept { message, .. }
            | Self::ServiceLeftOut { message }
            | Self::ProcessLeftOut { message }
            | Self::ExtensionOutdated { message, .. } => message,
        }
    }

    /// Reports whether the note is a warning, which says that something
    /// did not happen as asked.
    #[must_use]
    pub const fn is_warning(&self) -> bool {
        matches!(
            self,
            Self::SecretDefaulted { .. }
                | Self::NotStarted { .. }
                | Self::NotStopped { .. }
                | Self::CredentialsKept { .. }
                | Self::ServiceLeftOut { .. }
                | Self::ExtensionOutdated { .. }
        )
    }
}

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
    /// The process has not started since the last `mxv down`, or never.
    Stopped,
    /// phase started the process and it has not passed its readiness check
    /// yet, or its keeper runs and has not started it yet.
    Starting {
        /// The process id of a process, or `None` for a process that its
        /// keeper has not started.
        pid: Option<u32>,
    },
    /// phase sent the stop signal and the process has not exited yet.
    Stopping {
        /// The process id of a process.
        pid: Option<u32>,
    },
    /// phase's keeper is restarting the process under its restart policy.
    Restarting,
    /// phase cannot tell what the unit is doing and leaves it alone.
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
        !matches!(self, Self::Stopped | Self::Exited { .. })
    }
}

/// The kind of unit in a manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A process that mxv starts on the host.
    Process,
}

/// The host processes of a workspace that may run, as
/// [`Runs::footprint`](crate::Runs::footprint) finds them, whose memory a reclaim measures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Footprint {
    /// The process id of each host process, which is also its process
    /// group's id.
    pub pids: Vec<u32>,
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
    /// Always `None`; mxv no longer sandboxes host processes, and this field
    /// is retained for schema compatibility.
    pub sandbox: Option<String>,
    /// What `up` and `restart` found about the process beside its state.
    /// Every other command leaves it empty.
    pub notes: Vec<ProcessNote>,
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

/// What [`Runs::up`](crate::Runs::up) says beside its outcome.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Beside {
    /// The notes that no status of the outcome holds, as
    /// [`Runs::up`](crate::Runs::up) says.
    pub notes: Vec<ProcessNote>,
    /// What the start that ended `up` leaves to say, or `None` when no unit
    /// failed to start, when `up` was cancelled, and when phase failed without
    /// a report.
    pub failed: Option<FailedStart>,
}

/// What a start that failed leaves to say beside why it failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedStart {
    /// The unit whose start failed, which can be one of mxv's own apps.
    pub unit: String,
    /// The last five lines at most, but for blank ones, that the process
    /// wrote in this start. mxv hid in them each secret value that it gave a
    /// unit, and each login of a URL that it recognises. They are the process's own text, so a
    /// caller escapes them and marks them as the process's before it prints
    /// them. There are none for a process that an earlier operation started,
    /// because `up` may not know its secrets, none for a container, and none
    /// when the log cannot be read.
    pub last_lines: Vec<String>,
    /// Every other unit that `up` was to start and did not, in the order they
    /// start, also one that lacks a secret or that needs a unit without one. A
    /// unit that runs since an earlier operation can be among them.
    pub not_started: Vec<String>,
    /// Every other unit that `up` started and, once this one had failed,
    /// stopped. One that it could not stop is among them too, and a oneshot
    /// that ran to its end is not.
    pub stopped: Vec<String>,
}

/// The outcome of [`Runs::up`](crate::Runs::up).
#[derive(Debug)]
pub enum UpOutcome {
    /// Every selected process runs. It holds the selected processes in the
    /// order they started.
    Up(Vec<ProcessStatus>),
    /// Every selected process runs but those that `withheld` names, which
    /// did not start for want of a secret, and those that depend on them,
    /// whose statuses say so in a note. phase started nothing of the
    /// withheld units, and every other unit started as `Up` would have.
    Withheld {
        /// The processes that started, in the order they started, and the
        /// ones that depend on a withheld unit.
        statuses: Vec<ProcessStatus>,
        /// Each unit that did not start, with the secret that kept it.
        withheld: Vec<SecretFailure>,
    },
    /// The manifest declares no process with the name.
    UnknownProcess(String),
    /// Something outside the workspace holds a port that a process
    /// receives, so the process did not start.
    PortTaken {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The processes of the workspace whose process groups still have
        /// members and may hold the port, such as children that an exited
        /// process left behind. Empty when no group of the workspace lives,
        /// so a program outside the workspace holds the port.
        holders: Vec<String>,
    },
    /// A process exited before it was ready, or within the grace of a
    /// process without a readiness check.
    Exited {
        /// The process.
        process: String,
        /// Its exit code, or `None` when a signal ended it or `up` could not
        /// read how it ended, as for one that an earlier operation started.
        code: Option<i32>,
        /// The signal that ended it, or `None`.
        signal: Option<i32>,
        /// Its log file, or `None` for a container that phase runs, whose
        /// log comes from `docker logs`.
        log: Option<PathBuf>,
        /// Which operation started the process.
        started_by: StartedBy,
    },
    /// The readiness port of a process accepted a connection, and no member
    /// of the process's group listens on it, so another program answered.
    ForeignListener {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The process that holds the port, or `None` when it is one whose
        /// descriptors mxv may not read.
        pid: Option<u32>,
        /// The process's log file, or `None` for a container that phase
        /// runs.
        log: Option<PathBuf>,
        /// Which operation started the process. `up` stopped one that it
        /// started, and one from an earlier operation keeps running.
        started_by: StartedBy,
        /// The running units that depend on it, which a `mxv down` of it has
        /// to name too, or none when `up` stopped it.
        needed_by: Vec<String>,
    },
    /// The listen port answered, and the process that holds it descends
    /// from the process's shell but left the process group, as a daemon
    /// that starts a session of its own does. `mxv down` could not stop
    /// it, so `up` stopped it with the process.
    DetachedListener {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The descendant that holds the port, which `up` sent SIGKILL.
        pid: u32,
        /// The process's log file, or `None` for a container that phase
        /// runs.
        log: Option<PathBuf>,
    },
    /// A process ran past its readiness timeout before its readiness check
    /// passed.
    NotReady {
        /// The process.
        process: String,
        /// What `up` waited for.
        waited: Waited,
        /// The timeout it missed.
        timeout: Duration,
        /// Its log file, or `None` for a container that phase runs, whose
        /// log comes from `docker logs`.
        log: Option<PathBuf>,
        /// Which operation started the process.
        started_by: StartedBy,
        /// The running units that depend on it, which a `mxv down` of it has
        /// to name too, or none when `up` stopped it.
        needed_by: Vec<String>,
    },
    /// phase cannot run the manifest.
    Unrunnable(crate::phase_plan::Unrunnable),
    /// phase found a process group of a unit that an earlier stop left,
    /// which it could not stop or could not prove its own, so it started
    /// nothing more. `up` stopped what it had started.
    Left {
        /// The unit and its group.
        unstoppable: Unstoppable,
        /// The units that `up` did not reach, in phase's order.
        not_started: Vec<String>,
    },
}

/// What a readiness check that did not pass waited for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Waited {
    /// A connection to a port.
    Port {
        /// The readiness port's name.
        port: String,
        /// The host port.
        number: u16,
    },
    /// A log line that matches a pattern.
    Log {
        /// The pattern.
        pattern: String,
    },
    /// The exit of a oneshot, which is ready when it exits with status 0
    /// and has the fixed readiness timeout of a process without a `ready`
    /// table.
    Exit,
    /// The readiness check that mxv gives the server of a service, which no
    /// manifest names.
    Service,
}
