//! The failures of the process verbs `up`, `down`, `restart`, `status` and
//! `logs`, and of `remove` while processes run, each with a stable code and
//! a next step (KIT-3).
//!
//! This file holds the type. Its codes, its document and its message are in
//! the modules below.

use std::path::{Path, PathBuf};

use multiverse::phase::StartedBy;
use multiverse::{ManifestError, UnrunnableKind, Waited, Workspace};

use crate::failures::RemoveFlags;
use crate::failures::add::Given;
pub(crate) use codes::CODES;
pub use codes::{
    BUILD_FAILED, BUILD_TIMED_OUT, BUILD_UNSTARTABLE, MANIFEST_INVALID, MANIFEST_NAME_CLASH,
    MANIFEST_NEWER, MANIFEST_NO_CHECKOUT, MANIFEST_NOT_FOUND, MANIFEST_PROVIDED_UNKNOWN,
    MANIFEST_RESERVED, MANIFEST_STARMAP_FILE, MANIFEST_STARMAP_INVALID, MANIFEST_UNIT_NAME,
    MANIFEST_UNKNOWN_KEY, MANIFEST_UNREADABLE, MANIFEST_UNRUNNABLE, MYSQL_DATA_UNREADABLE,
    MYSQL_SOCKET_PATH, PERMISSIONS_NOT_GRANTED, PLAN_CHECK, PORT_NOT_FOUND, PORT_TAKEN,
    POSTGRES_CLUSTER_UNREADABLE, POSTGRES_CLUSTER_VERSION, PROCESS_DETACHED_LISTENER,
    PROCESS_EXITED, PROCESS_FOREIGN_LISTENER, PROCESS_NOT_FOUND, PROCESS_NOT_READY,
    PROCESS_STILL_NEEDED, PROCESS_UNSTOPPABLE, SECRET_NOT_GRANTED, SECRET_SET_IN_MANIFEST,
    SECRET_UNAVAILABLE, SERVICE_BINARY_MISSING, SERVICE_BINARY_TOO_OLD,
    SERVICE_BINARY_WRONG_SERVER, SERVICE_EXTENSION_MISSING, SERVICE_SANDBOX_UNAVAILABLE,
    TASK_AMBIGUOUS, TASK_UNKNOWN, VOLUME_RENAMED, WORKSPACE_NOT_CURRENT, WORKSPACE_RUNNING,
    WORKSPACE_VOLUMES,
};
pub(crate) use grants::{GrantCall, GrantFailure, RevokeFailure, Revokee};
pub(crate) use lacking::{Asking, Lacking, Start};
use secrets::Withheld;

mod binds;
mod codes;
mod fields;
mod grants;
pub(crate) mod hints;
mod lacking;
mod manifest;
mod message;
mod ready;
mod recovery;
pub(crate) mod secrets;
#[cfg(test)]
pub(crate) mod tests;
mod transition;
mod unfinished;
mod unrunnable;

pub(crate) use unfinished::{Partly, Unfinished};
pub(crate) use unrunnable::TaskCall;

/// A failure of a process verb.
#[derive(Debug)]
pub(crate) enum RunFailure {
    /// The command line names no workspace, and the current directory is
    /// in none.
    NotCurrent,
    /// The workspace's checkout has no `mxv.toml`.
    ManifestMissing {
        /// The checkout.
        checkout: PathBuf,
        /// The path of the workspace manifest, which does not exist either.
        workspace: PathBuf,
    },
    /// The manifest cannot be read or understood.
    Manifest {
        /// What is wrong with it.
        error: Box<ManifestError>,
        /// The name of the workspace whose manifest it is, or `None` when
        /// the command names no workspace that is there, as `mxv new`.
        workspace: Option<String>,
    },
    /// The workspace knows no process with the name.
    UnknownProcess {
        /// The workspace's name.
        workspace: String,
        /// The process's name.
        process: String,
    },
    /// A process's `build` ended with a status other than 0.
    BuildFailed {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The build's exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The signal that ended the build, or `None`.
        signal: Option<i32>,
    },
    /// A process's `build` could not start.
    BuildUnstartable {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// Why, in phase's words.
        reason: String,
    },
    /// A process's `build` outlived the deadline of the command's builds.
    BuildTimedOut {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// How many seconds the builds ran.
        seconds: u64,
    },
    /// Something outside the workspace holds a port that a process
    /// receives.
    PortTaken {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The workspace's processes whose groups still have members and
        /// may hold the port, or empty when none does.
        holders: Vec<String>,
    },
    /// The manifest declares no port with the name.
    UnknownPort {
        /// The workspace's name.
        workspace: String,
        /// The port's name.
        port: String,
    },
    /// A process exited before it was ready.
    Exited {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// Its exit code, or `None` when a signal ended it or `up` could not
        /// read how it ended.
        code: Option<i32>,
        /// The signal that ended it, or `None`.
        signal: Option<i32>,
        /// Its log, or `None` for a container, whose output docker keeps.
        log: Option<Box<Path>>,
        /// Which operation started the process.
        started_by: StartedBy,
    },
    /// A process missed its readiness timeout.
    NotReady {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// What `up` waited for.
        waited: Box<Waited>,
        /// The timeout in seconds.
        seconds: u64,
        /// Its log, or `None` for a container, whose output docker keeps.
        log: Option<Box<Path>>,
        /// Which operation started the process.
        started_by: StartedBy,
        /// The running units that depend on it, or none when mxv stopped it.
        needed_by: Vec<String>,
    },
    /// Another program answered on a process's readiness port.
    ForeignListener {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The process that holds the port, or `None` when mxv may not
        /// read its descriptors.
        pid: Option<u32>,
        /// The process's log, or `None` for a container, whose output
        /// docker keeps.
        log: Option<Box<Path>>,
        /// Which operation started the process.
        started_by: StartedBy,
        /// The running units that depend on it, or none when mxv stopped it.
        needed_by: Vec<String>,
    },
    /// A descendant of a process that left the process's group held its
    /// listen port, so `up` stopped both.
    DetachedListener {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The descendant.
        pid: u32,
        /// The process's log, or `None` for a container, whose output
        /// docker keeps.
        log: Option<Box<Path>>,
    },
    /// A process group outlived SIGKILL, or `down` left it alone because
    /// it could not prove the group its own.
    Unstoppable {
        /// The process.
        process: String,
        /// Its process group's id.
        pid: u32,
        /// Whether `down` left the group without signalling it, because
        /// the process that led it has ended and nothing proves that the
        /// members left in it are the ones `up` started.
        unverified: bool,
        /// The units that an `up` which found the group did not start, or
        /// none for `down`.
        not_started: Vec<String>,
    },
    /// The workspace has running processes, so `remove` refuses.
    Running {
        /// The workspace's name.
        workspace: String,
        /// The running processes.
        processes: Vec<String>,
    },
    /// `mxv add` would prefix the names of volumes that hold the data of
    /// the workspace's one checkout, so its containers would start on
    /// empty volumes and the old ones would sit unused.
    VolumeRenamed {
        /// The workspace's name.
        workspace: String,
        /// The volumes, each with its old and new docker name.
        volumes: Vec<multiverse::RenamedVolume>,
        /// The `mxv add` that the caller ran.
        given: Box<Given>,
    },
    /// The workspace's plan cannot be run by phase.
    Unrunnable {
        /// What kind of problem it is, boxed so that the failure stays
        /// small.
        kind: Box<UnrunnableKind>,
        /// The workspace's name.
        workspace: String,
        /// The unit at fault, or `None` when the fault is the manifest's.
        unit: Option<String>,
        /// What phase refused.
        message: String,
        /// The mise task that `mxv run` was asked for, or `None` for any
        /// other command and a declared task. A mise task receives every
        /// service, and mxv cannot know whether it uses the one at fault.
        mise_task: Option<Box<TaskCall>>,
        /// Whether the caller gave `--now` to `mxv up` or `mxv restart`.
        now: bool,
    },
    /// A selected host unit is new or asks for more than the grant of the
    /// workspace's repository, and no person at a terminal granted it, so
    /// the command built, stopped, started and ran nothing.
    PermissionsNotGranted {
        /// The workspace's name.
        workspace: String,
        /// The repositories that ask, and the workspace when units that belong to
        /// no repository do.
        asking: Vec<Asking>,
        /// What no person granted, boxed so that the failure stays small.
        lacking: Box<Lacking>,
        /// Whether a person at a terminal answered something other than
        /// yes, rather than no person being able to answer.
        declined: bool,
        /// The units that the caller named, or none for all of them.
        units: Vec<String>,
        /// Whether the caller ran `mxv restart`.
        restart: bool,
        /// Whether the caller gave `--now`.
        now: bool,
    },
    /// `mxv down` kept a named unit running, because running units that it
    /// does not stop depend on it.
    StillNeeded {
        /// The workspace's name.
        workspace: String,
        /// The kept unit.
        unit: String,
        /// The running units that need it.
        by: Vec<String>,
        /// Those of `by` whose state phase cannot tell.
        unknown: Vec<String>,
    },
    /// `up` or `restart` left a unit out, because a required secret
    /// variable of its starmap file has no value: no person granted its
    /// reference, or its store could not give it. Every other unit
    /// started.
    Secret {
        /// The workspace's name.
        workspace: String,
        /// The unit, the variable, why, and an approved `sign_in`.
        failure: Box<Withheld>,
    },
    /// The workspace has docker volumes, which may hold data, so `remove`
    /// keeps the workspace unless `--delete-volumes` allows deleting them.
    Volumes {
        /// The workspace's name.
        workspace: String,
        /// The volumes.
        volumes: Vec<String>,
        /// What the caller gave.
        flags: RemoveFlags,
    },
}

impl RunFailure {
    /// Returns the failure of `error` in a manifest that no workspace reads
    /// yet.
    pub(crate) fn manifest(error: ManifestError) -> Self {
        Self::Manifest {
            error: Box::new(error),
            workspace: None,
        }
    }

    /// Returns the failure of an error in the manifest of `workspace`.
    pub(crate) fn manifest_of(workspace: &Workspace) -> impl FnOnce(ManifestError) -> Self {
        let workspace = Some(workspace.name.to_string());
        |error| Self::Manifest {
            error: Box::new(error),
            workspace,
        }
    }
}

impl std::error::Error for RunFailure {}
