//! The failures of phase's operations.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use crate::env::EnvironmentError;
use crate::name::{AppName, ProcessName, WorkspaceId};

mod message;
#[cfg(test)]
mod tests;

/// A failure of one of [`Phase`](crate::Phase)'s operations.
#[derive(Debug)]
#[non_exhaustive]
pub enum PhaseError {
    /// The operation is declared but phase does not carry it out yet.
    #[non_exhaustive]
    NotBuilt {
        /// The operation.
        operation: Operation,
    },
    /// A resolver could not supply a value of the app's environment, so
    /// phase started nothing.
    #[non_exhaustive]
    Environment {
        /// The app.
        app: AppName,
        /// The resolver's failure.
        source: EnvironmentError,
    },
    /// Another `up`, `down`, `restart` or `sweep` of the workspace held its
    /// lifecycle lock for all of the lock wait, so this operation did
    /// nothing.
    #[non_exhaustive]
    Busy {
        /// The workspace's stable id.
        workspace: WorkspaceId,
        /// How long the operation waited for the lock.
        waited: Duration,
    },
    /// The workspace's run record cannot be read, so phase does nothing to
    /// that workspace. Other workspaces are unaffected.
    #[non_exhaustive]
    RecordUnreadable {
        /// The workspace's stable id.
        workspace: WorkspaceId,
        /// The record's file.
        path: PathBuf,
        /// Why it cannot be read.
        reason: String,
    },
    /// A newer phase wrote the workspace's run record, so this phase does
    /// nothing to that workspace until it is upgraded.
    #[non_exhaustive]
    NewerRecord {
        /// The workspace's stable id.
        workspace: WorkspaceId,
        /// The record's file.
        path: PathBuf,
        /// The record's schema, such as `phase/run/v2`.
        schema: String,
    },
    /// A grant file cannot be read, so phase compares no permissions with
    /// it and the host starts nothing that the grant covers.
    #[non_exhaustive]
    GrantsUnreadable {
        /// The grant file.
        path: PathBuf,
        /// Why it cannot be read.
        reason: String,
    },
    /// A newer phase wrote a grant file, so this phase does not use it
    /// until it is upgraded.
    #[non_exhaustive]
    NewerGrants {
        /// The grant file.
        path: PathBuf,
        /// The file's schema, such as `phase/grants/v2`.
        schema: String,
    },
    /// Another grant held the lock of a grant file for all of the lock
    /// wait, so this grant wrote nothing.
    #[non_exhaustive]
    GrantsBusy {
        /// The lock file.
        path: PathBuf,
        /// How long the grant waited for the lock.
        waited: Duration,
    },
    /// phase cannot write a file of its state directory.
    #[non_exhaustive]
    StateUnwritable {
        /// The file or directory.
        path: PathBuf,
        /// The failure.
        source: io::Error,
    },
    /// phase cannot read a process's log file.
    #[non_exhaustive]
    LogUnreadable {
        /// The log file.
        path: PathBuf,
        /// The failure.
        source: io::Error,
    },
    /// phase cannot read the process table or signal a process.
    #[non_exhaustive]
    ProcessTable {
        /// What failed.
        message: String,
    },
    /// The keeper of a host process could not start, refused its
    /// specification, or gave no handshake before the deadline, so the
    /// process did not start.
    #[non_exhaustive]
    KeeperUnstartable {
        /// The app.
        app: AppName,
        /// The process.
        process: ProcessName,
        /// Why, which holds no environment value.
        reason: String,
    },
    /// The keeper of a host process started, and could not start the
    /// process, for example because its program does not exist.
    #[non_exhaustive]
    ProcessUnstartable {
        /// The app.
        app: AppName,
        /// The process.
        process: ProcessName,
        /// Why, which holds no environment value.
        reason: String,
    },
    /// phase cannot run the app yet, because what it needs is a later
    /// release's work.
    #[non_exhaustive]
    NotRunnable {
        /// The app.
        app: AppName,
        /// What the app needs.
        reason: NotRunnable,
    },
    /// The selection names an app or a process that the plan lacks.
    #[non_exhaustive]
    UnknownTarget {
        /// The target as `APP` or `APP/PROCESS`.
        target: String,
    },
    /// `exec` could not start the command in the context of a process, for
    /// example because its program does not exist or its sandbox cannot
    /// be built.
    #[non_exhaustive]
    ExecUnstartable {
        /// The app.
        app: AppName,
        /// The process whose context the command runs in.
        process: ProcessName,
        /// Why, which holds no environment value.
        reason: String,
    },
    /// `exec` refused a sandboxed host command under
    /// [`ExecIo::Inherit`](crate::ExecIo::Inherit) whose caller said its
    /// standard input is a terminal, or whose caller's standard input,
    /// output or error is one. A sandboxed command runs in a session of its
    /// own with no controlling terminal, so that it cannot push input into
    /// the caller's shell or read what the user types, and phase does not
    /// relay a terminal to it yet.
    #[non_exhaustive]
    ExecNeedsTerminal {
        /// The app.
        app: AppName,
        /// The process whose context the command would run in.
        process: ProcessName,
    },
    /// phase tried to record a change to an object that the run record does
    /// not name, which is a fault in phase.
    #[non_exhaustive]
    Unplanned {
        /// The workspace's stable id.
        workspace: WorkspaceId,
        /// The object.
        object: String,
    },
}

impl PhaseError {
    /// Returns the stable code of the failure, such as
    /// `phase::record::unreadable`, which a program can match on.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotBuilt { .. } => "phase::not_built",
            Self::Environment { .. } => "phase::environment",
            Self::Busy { .. } => "phase::lock::busy",
            Self::RecordUnreadable { .. } => "phase::record::unreadable",
            Self::NewerRecord { .. } => "phase::record::newer",
            Self::GrantsUnreadable { .. } => "phase::grants::unreadable",
            Self::NewerGrants { .. } => "phase::grants::newer",
            Self::GrantsBusy { .. } => "phase::lock::busy",
            Self::StateUnwritable { .. } => "phase::state::unwritable",
            Self::LogUnreadable { .. } => "phase::log::unreadable",
            Self::ProcessTable { .. } => "phase::process_table",
            Self::KeeperUnstartable { .. } => "phase::keeper::unstartable",
            Self::ProcessUnstartable { .. } => "phase::process::unstartable",
            Self::NotRunnable { .. } => "phase::app::not_runnable",
            Self::UnknownTarget { .. } => "phase::select::unknown",
            Self::ExecUnstartable { .. } => "phase::exec::unstartable",
            Self::ExecNeedsTerminal { .. } => "phase::exec::sandboxed_terminal",
            Self::Unplanned { .. } => "phase::record::unplanned",
        }
    }
}

/// What an app needs that phase cannot do yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotRunnable {
    /// The app's program comes from a release, which phase does not
    /// download and verify yet.
    Release,
    /// The app's program is built from its checkout, which phase does not
    /// do yet.
    CheckoutBuild,
}

/// One of [`Phase`](crate::Phase)'s operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operation {
    /// [`Phase::up`](crate::Phase::up).
    Up,
    /// [`Phase::down`](crate::Phase::down).
    Down,
    /// [`Phase::status`](crate::Phase::status).
    Status,
    /// [`Phase::logs`](crate::Phase::logs).
    Logs,
    /// [`Phase::sweep`](crate::Phase::sweep).
    Sweep,
    /// [`Phase::exec`](crate::Phase::exec).
    Exec,
    /// [`Phase::restart`](crate::Phase::restart).
    Restart,
}

impl std::error::Error for PhaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Environment { source, .. } => Some(source),
            Self::StateUnwritable { source, .. } | Self::LogUnreadable { source, .. } => {
                Some(source)
            }
            Self::NotBuilt { .. }
            | Self::Busy { .. }
            | Self::RecordUnreadable { .. }
            | Self::NewerRecord { .. }
            | Self::GrantsUnreadable { .. }
            | Self::NewerGrants { .. }
            | Self::GrantsBusy { .. }
            | Self::ProcessTable { .. }
            | Self::KeeperUnstartable { .. }
            | Self::ProcessUnstartable { .. }
            | Self::NotRunnable { .. }
            | Self::UnknownTarget { .. }
            | Self::ExecUnstartable { .. }
            | Self::ExecNeedsTerminal { .. }
            | Self::Unplanned { .. } => None,
        }
    }
}
