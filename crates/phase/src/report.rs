//! The report that `up`, `down` and `restart` return.

use serde::{Deserialize, Serialize};

use crate::name::{AppName, PortName, ProcessName};

mod outcome;
mod start_problem;
#[cfg(test)]
mod tests;

pub use outcome::AppOutcome;
pub use start_problem::{StartProblem, StartedBy};

/// What `up`, `down` or `restart` did to each app it acted on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Report {
    /// One entry per app, in the order phase acted on them.
    pub apps: Vec<AppReport>,
}

impl Report {
    /// Returns the report of `apps`.
    #[must_use]
    pub const fn new(apps: Vec<AppReport>) -> Self {
        Self { apps }
    }
}

/// What an operation did to one app. In JSON the outcome's fields sit
/// beside `app`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AppReport {
    /// The app.
    pub app: AppName,
    /// What happened to it.
    #[serde(flatten)]
    pub outcome: AppOutcome,
    /// What else phase found about the app's processes, such as a port
    /// whose listener it could not find. JSON leaves out an empty list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// How many bytes the log of the process that failed held when this
    /// operation started that process, for
    /// [`Phase::log_of_failed_start`](crate::Phase::log_of_failed_start).
    /// JSON leaves it out.
    #[serde(skip)]
    pub(crate) log_start: Option<u64>,
}

impl AppReport {
    /// Returns the report that `outcome` happened to `app`, with no notes.
    #[must_use]
    pub const fn new(app: AppName, outcome: AppOutcome) -> Self {
        Self {
            app,
            outcome,
            notes: Vec::new(),
            log_start: None,
        }
    }

    /// Returns this report with `notes`.
    #[must_use]
    pub fn with_notes(mut self, notes: Vec<Note>) -> Self {
        self.notes = notes;
        self
    }
}

/// Something phase found about one process of an app, beside the app's
/// outcome. In JSON its kind is `note`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "kebab-case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Note {
    /// phase could not find what listens on the process's port, so it did
    /// not check the port before the start, or after readiness or a stop.
    /// It did not let that block the start.
    #[non_exhaustive]
    ListenerUnknown {
        /// The process.
        process: ProcessName,
        /// The app port.
        port: PortName,
        /// Why phase could not tell, which holds no environment value.
        reason: String,
    },
    /// The process's group is gone after a stop, and another process still
    /// holds its port. phase cannot prove that the holder is its own, so it
    /// did not signal it.
    #[non_exhaustive]
    DetachedListener {
        /// The process.
        process: ProcessName,
        /// The app port.
        port: PortName,
        /// The pids of the processes that hold the port.
        holders: Vec<u32>,
    },
    /// phase may not read the process that the run record names, so it
    /// cannot prove the process is its own. phase left it alone, and the
    /// run record keeps it.
    #[non_exhaustive]
    NotOurs {
        /// The process.
        process: ProcessName,
    },
    /// The process led its group and has gone, and a group with its id
    /// still has a live member, but nothing proves that group is the one
    /// phase started: another program may have taken the free pid and led
    /// a new group with it. phase did not signal the group, and the run
    /// record keeps the process.
    #[non_exhaustive]
    GroupUnverified {
        /// The process.
        process: ProcessName,
        /// The group that phase left alone.
        group: u32,
    },
    /// Something of the process's group was still there after `KILL` and
    /// the kill wait. The run record keeps it, and `sweep` can try again.
    #[non_exhaustive]
    Unstoppable {
        /// The process.
        process: ProcessName,
        /// The group that is left.
        group: u32,
    },
    /// `up` rewrote the secret files of the process's running container
    /// from a fresh environment, and the container kept running.
    #[non_exhaustive]
    SecretsRewritten {
        /// The process.
        process: ProcessName,
        /// How many secret files `up` wrote.
        files: usize,
        /// How many files of optional secrets that lost their value `up`
        /// removed.
        removed: usize,
        /// What happened, as a sentence that names the app and the process,
        /// such as `rewrote 2 secret files of db/server`.
        message: String,
    },
    /// `up` could not rewrite the secret files of the process's running
    /// container, so the container still runs with its earlier files. A
    /// failed rewrite leaves those files whole, apart from a file of a
    /// lapsed optional secret whose removal failed, which the message
    /// names. The next `up` tries again.
    #[non_exhaustive]
    SecretsKept {
        /// The process.
        process: ProcessName,
        /// What happened and why, as a sentence that names the app and the
        /// process and holds no value, such as `db/server still runs with
        /// its earlier secret files: vault could not supply the variable
        /// TOKEN`.
        message: String,
    },
    /// `up` stopped the running process and started it again from the
    /// current plan, because its part of the plan or a value that it uses
    /// changed since phase started it, or because the run record does not
    /// say which part or which values phase started it from, as in a record
    /// that an older phase wrote. The part covers the app's runner, source,
    /// ports, permissions and override names, and the process's own plan.
    /// The values are those of
    /// [`ProcessPlan::compared`](crate::ProcessPlan::compared), and never a
    /// secret's.
    #[non_exhaustive]
    PlanChanged {
        /// The process.
        process: ProcessName,
        /// What happened and why, as a sentence that names the app and the
        /// process, such as `restarted api/server because its part of the
        /// plan changed`.
        message: String,
    },
    /// `up` found the app's containers running and could not check the
    /// owner of a volume that they mount, so it left the volume as it was.
    /// The next `up` checks it again.
    #[non_exhaustive]
    VolumeOwnerUnchecked {
        /// What happened and why, as a sentence that names the app and
        /// holds no text from an image's `USER`.
        message: String,
    },
    /// The process ran under the sandbox and ended before it was ready, so
    /// the sandbox may have denied it something. The message says where
    /// the denials show.
    #[non_exhaustive]
    Sandboxed {
        /// The process.
        process: ProcessName,
        /// Where the sandbox's denials show, as a sentence that holds no
        /// value.
        message: String,
    },
}

impl Note {
    /// Returns the note that `process` ran under the sandbox, with
    /// `message`, which says where the sandbox's denials show.
    #[must_use]
    pub const fn sandboxed(process: ProcessName, message: String) -> Self {
        Self::Sandboxed { process, message }
    }

    /// Returns the note that phase could not find the listener of `port`
    /// of `process`, because of `reason`.
    #[must_use]
    pub const fn listener_unknown(process: ProcessName, port: PortName, reason: String) -> Self {
        Self::ListenerUnknown {
            process,
            port,
            reason,
        }
    }

    /// Returns the note that `holders` still hold `port` of `process`
    /// after its group is gone.
    #[must_use]
    pub const fn detached_listener(
        process: ProcessName,
        port: PortName,
        holders: Vec<u32>,
    ) -> Self {
        Self::DetachedListener {
            process,
            port,
            holders,
        }
    }

    /// Returns the note that phase cannot prove `process` is its own.
    #[must_use]
    pub const fn not_ours(process: ProcessName) -> Self {
        Self::NotOurs { process }
    }

    /// Returns the note that phase left `group`, whose leader `process` has
    /// gone, because nothing proves the group is its own.
    #[must_use]
    pub const fn group_unverified(process: ProcessName, group: u32) -> Self {
        Self::GroupUnverified { process, group }
    }

    /// Returns the note that `group` of `process` survived `KILL`.
    #[must_use]
    pub const fn unstoppable(process: ProcessName, group: u32) -> Self {
        Self::Unstoppable { process, group }
    }

    /// Returns the note that `up` wrote `files` secret files of `process`
    /// of `app` and removed `removed` files of lapsed optional secrets.
    #[must_use]
    pub fn secrets_rewritten(
        app: &AppName,
        process: ProcessName,
        files: usize,
        removed: usize,
    ) -> Self {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let mut message = format!(
            "rewrote {files} secret file{} of {app}/{process}",
            plural(files)
        );
        if removed > 0 {
            message.push_str(&format!(
                " and removed {removed} file{} of lapsed optional secrets",
                plural(removed)
            ));
        }
        Self::SecretsRewritten {
            process,
            files,
            removed,
            message,
        }
    }

    /// Returns the note that `up` restarted `process` of `app` because its
    /// part of the plan changed.
    #[must_use]
    pub fn plan_changed(app: &AppName, process: ProcessName) -> Self {
        let message = format!("restarted {app}/{process} because its part of the plan changed");
        Self::PlanChanged { process, message }
    }

    /// Returns the note that `up` restarted `process` of `app` because the
    /// run record does not say which part of the plan phase started it
    /// from.
    #[must_use]
    pub fn plan_unrecorded(app: &AppName, process: ProcessName) -> Self {
        let message = format!(
            "restarted {app}/{process} because the run record does not say which part of the plan it started from"
        );
        Self::PlanChanged { process, message }
    }

    /// Returns the note that `up` restarted `process` of `app` because the
    /// value of a variable that its plan compares changed.
    #[must_use]
    pub fn value_changed(app: &AppName, process: ProcessName) -> Self {
        let message =
            format!("restarted {app}/{process} because the value of a variable it uses changed");
        Self::PlanChanged { process, message }
    }

    /// Returns the note that `up` restarted `process` of `app` because the
    /// run record does not say which values phase started it with.
    #[must_use]
    pub fn values_unrecorded(app: &AppName, process: ProcessName) -> Self {
        let message = format!(
            "restarted {app}/{process} because the run record does not say which values it started with"
        );
        Self::PlanChanged { process, message }
    }

    /// Returns the note that `up` could not check the owner of a volume of
    /// the running containers of `app`, because of `reason`.
    #[must_use]
    pub fn volume_owner_unchecked(app: &AppName, reason: &str) -> Self {
        Self::VolumeOwnerUnchecked {
            message: format!(
                "{app} is running and phase did not check the owner of its volumes: {reason}"
            ),
        }
    }

    /// Returns the note that `process` of `app` still runs with its earlier
    /// secret files, because of `reason`, which holds no value.
    #[must_use]
    pub fn secrets_kept(app: &AppName, process: ProcessName, reason: &str) -> Self {
        let message = format!("{app}/{process} still runs with its earlier secret files: {reason}");
        Self::SecretsKept { process, message }
    }
}
