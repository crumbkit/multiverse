//! Why a process failed to start, and which operation had started it.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::name::PortName;

/// Which operation started a process that did not become ready. phase stops
/// what the operation started and leaves the rest running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum StartedBy {
    /// The operation that reports the failure, which stopped the process.
    #[default]
    ThisOperation,
    /// An earlier operation, which ended before the process was ready. The
    /// operation that reports the failure only waited for the process and
    /// did not stop it.
    EarlierOperation,
}

impl StartedBy {
    /// Reports whether the operation that reports the failure started the
    /// process.
    #[must_use]
    pub const fn is_this_operation(&self) -> bool {
        matches!(self, Self::ThisOperation)
    }
}

/// Why a process failed to start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub enum StartProblem {
    /// Another process already listened on the process's port, so phase did
    /// not start it.
    #[non_exhaustive]
    PortTaken {
        /// The app port.
        port: PortName,
        /// The pids of the processes that hold the port, which may be empty
        /// when the operating system does not say.
        holders: Vec<u32>,
    },
    /// The process exited before it was ready, or a oneshot exited with a
    /// status other than 0. The problem holds nothing that the process
    /// wrote, because its output may hold a secret value: its log holds
    /// the output, and the host program's `logs` command shows it.
    #[non_exhaustive]
    Exited {
        /// The exit status, or `None` when a signal ended the process or
        /// phase could not read the status.
        code: Option<i32>,
        /// The signal that ended the process, or `None`.
        signal: Option<i32>,
    },
    /// The process did not become ready within its ready timeout.
    #[non_exhaustive]
    NotReady {
        /// How long phase waited.
        #[serde(rename = "waited_ms", with = "crate::millis")]
        waited: Duration,
    },
    /// The process's port answered, but a process outside the app's process
    /// group holds it, so the probe was not reaching the app.
    #[non_exhaustive]
    ForeignListener {
        /// The app port.
        port: PortName,
        /// The pids of the processes that hold the port.
        holders: Vec<u32>,
    },
}

impl std::fmt::Display for StartProblem {
    /// Describes the problem in one sentence. It names an exit's status or
    /// signal and points to the process's log, and holds nothing that the
    /// process wrote.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PortTaken { port, .. } => {
                write!(
                    formatter,
                    "another process already listens on its port {port}"
                )
            }
            Self::Exited { code, signal } => {
                match (code, signal) {
                    (_, Some(signal)) => write!(formatter, "signal {signal} ended it")?,
                    (Some(code), None) => write!(formatter, "it exited with status {code}")?,
                    (None, None) => {
                        formatter.write_str("it exited with a status phase could not read")?
                    }
                }
                formatter.write_str(
                    "; its log holds its output, which the host program's `logs` command shows, such as `mxv logs <app>`",
                )
            }
            Self::NotReady { waited } => write!(
                formatter,
                "it was not ready after {} ms",
                waited.as_millis()
            ),
            Self::ForeignListener { port, .. } => write!(
                formatter,
                "a process outside its app listens on its port {port}"
            ),
        }
    }
}

impl StartProblem {
    /// Returns the problem of `port` being held by the processes `holders`
    /// before the process started.
    #[must_use]
    pub const fn port_taken(port: PortName, holders: Vec<u32>) -> Self {
        Self::PortTaken { port, holders }
    }

    /// Returns the problem of the process exiting with `code` or `signal`
    /// before it was ready.
    #[must_use]
    pub const fn exited(code: Option<i32>, signal: Option<i32>) -> Self {
        Self::Exited { code, signal }
    }

    /// Returns the problem of the process not becoming ready after
    /// `waited`.
    #[must_use]
    pub const fn not_ready(waited: Duration) -> Self {
        Self::NotReady { waited }
    }

    /// Returns the problem of `port` being held by the processes `holders`,
    /// which are outside the app's process group.
    #[must_use]
    pub const fn foreign_listener(port: PortName, holders: Vec<u32>) -> Self {
        Self::ForeignListener { port, holders }
    }
}
