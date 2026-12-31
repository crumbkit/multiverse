//! How [`Runs::up`](crate::Runs::up) ended, and what a check that did not
//! pass waited for.

use std::path::PathBuf;
use std::time::Duration;

use phase::StartedBy;

use super::{ProcessStatus, Unstoppable};
use crate::phase_plan::secrets::SecretFailure;

/// The most lines of a unit's log that a failed start quotes, its last ones.
pub const QUOTED_LINES: usize = 5;

/// What a start that failed leaves to say beside why it failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedStart {
    /// The last [`QUOTED_LINES`] lines, but for blank ones, that the process
    /// wrote in this start. mxv hid in them each secret value that it gave a
    /// unit, and the login of each URL. They are the process's own text, so a
    /// caller escapes them and marks them as the process's before it prints
    /// them. There are none for a process that an earlier operation started,
    /// because `up` may not know its secrets, none for a container, and none
    /// when the log cannot be read.
    pub last_lines: Vec<String>,
    /// The units that `up` did not reach, in phase's order.
    pub not_started: Vec<String>,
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
        /// What the start leaves to say beside why it failed.
        failed: FailedStart,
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
        /// What the start leaves to say beside why it failed.
        failed: FailedStart,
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
        /// What the start leaves to say beside why it failed.
        failed: FailedStart,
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
        /// What the start leaves to say beside why it failed.
        failed: FailedStart,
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
