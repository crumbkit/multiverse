//! Reads, writes and removes the record of a workspace's run, and takes the
//! workspace's lifecycle lock.
//!
//! The record of a workspace is `<state_dir>/runs/<workspace-id>.json`. The
//! store writes it with crumbkit-durable's `write_atomically`, which writes
//! a temporary file `.<name>.<pid>.<n>.tmp` beside it with mode 0600, syncs
//! the file, renames it over the record and syncs the directory, so a
//! reader sees the old record or the new one and never part of one. A
//! reader opens the record read-only and takes no lock.
//!
//! The lifecycle lock of a workspace is crumbkit-durable's `PathLock`, an
//! exclusive `flock` on `<state_dir>/runs/<workspace-id>.lock`, which `up`,
//! `down`, `restart` and `sweep` hold while they change what runs. The
//! operating system releases it when the file closes, which happens when
//! the [`LifecycleLock`] drops or the process that holds it ends, so a
//! crashed phase leaves no stale lock. The lock file is never deleted.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crumbkit_durable::PathLock;

use super::{Unreplaced, open, replace_file, secure_dir, sync_directory, take_lock};
use crate::error::PhaseError;
use crate::name::WorkspaceId;
use crate::printable::in_quotes;
use crate::record::run::{RUN_VERSION, RunRecord, RunSchema};

/// The most bytes of a run record that the store reads. A larger record is
/// unreadable.
const MOST_RECORD_BYTES: u64 = 1024 * 1024;

/// The schema prefix of every version of the run record.
const SCHEMA_PREFIX: &str = "phase/run/v";

/// The run records and lifecycle locks under one state directory.
#[derive(Clone, Debug)]
pub(crate) struct RunStore {
    /// The directory `<state_dir>/runs`.
    dir: PathBuf,
}

/// A held lifecycle lock, which the operating system releases when it
/// drops.
#[derive(Debug)]
#[must_use = "the lock is released when it drops"]
pub(crate) struct LifecycleLock {
    /// The held lock, which lasts while its file is open.
    _lock: PathLock,
}

/// A run record as [`RunStore::read_written`] found it on disk.
#[derive(Clone, Debug)]
pub(crate) struct Written {
    /// The record.
    pub(crate) record: RunRecord,
    /// When the record's file was last written.
    pub(crate) at: SystemTime,
}

/// The part of a record that the store reads first, so a record of a newer
/// version is refused before its other fields are read.
#[derive(Deserialize)]
struct Versioned {
    /// The record's schema, such as `phase/run/v1`.
    schema: String,
}

impl RunStore {
    /// Returns the store of the run records under `state_dir`.
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self {
            dir: state_dir.join("runs"),
        }
    }

    /// Returns the path of the record of `workspace`.
    pub(crate) fn path(&self, workspace: &WorkspaceId) -> PathBuf {
        self.dir.join(format!("{workspace}.json"))
    }

    /// Returns the path of the lock file of `workspace`.
    fn lock_path(&self, workspace: &WorkspaceId) -> PathBuf {
        self.dir.join(format!("{workspace}.lock"))
    }

    /// Returns the record of `workspace`, or `None` when it has none. It
    /// opens the record read-only and takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::NewerRecord`] when a newer phase wrote the
    /// record, and [`PhaseError::RecordUnreadable`] when it cannot be read
    /// or is no run record of `workspace`.
    pub(crate) fn read(&self, workspace: &WorkspaceId) -> Result<Option<RunRecord>, PhaseError> {
        Ok(self.read_written(workspace)?.map(|written| written.record))
    }

    /// Returns the record of `workspace` as [`RunStore::read`] does, with
    /// the time at which the file that it read was last written.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RunStore::read`].
    pub(crate) fn read_written(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<Option<Written>, PhaseError> {
        let path = self.path(workspace);
        let unreadable = |reason: String| PhaseError::RecordUnreadable {
            workspace: workspace.clone(),
            path: path.clone(),
            reason,
        };
        let file = match open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(error.to_string())),
        };
        let at = file
            .metadata()
            .and_then(|metadata| metadata.modified())
            .map_err(|error| unreadable(error.to_string()))?;
        let mut bytes = Vec::new();
        file.take(MOST_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| unreadable(error.to_string()))?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MOST_RECORD_BYTES {
            return Err(unreadable(format!(
                "it holds more than {MOST_RECORD_BYTES} bytes"
            )));
        }
        let versioned: Versioned =
            serde_json::from_slice(&bytes).map_err(|error| unreadable(in_quotes(&error)))?;
        let version = versioned
            .schema
            .strip_prefix(SCHEMA_PREFIX)
            .and_then(|version| version.parse::<u32>().ok())
            .ok_or_else(|| {
                unreadable(format!(
                    "its schema {} is no run record",
                    in_quotes(&versioned.schema)
                ))
            })?;
        if version > RUN_VERSION {
            return Err(PhaseError::NewerRecord {
                workspace: workspace.clone(),
                path,
                schema: versioned.schema,
            });
        }
        let mut record: RunRecord =
            serde_json::from_slice(&bytes).map_err(|error| unreadable(in_quotes(&error)))?;
        // An older record reads as the current version with the fields it
        // lacks at their defaults, and phase writes it back as the current
        // version.
        record.schema = RunSchema::CURRENT;
        if &record.workspace != workspace {
            return Err(unreadable(format!(
                "it names the workspace {}",
                in_quotes(&record.workspace)
            )));
        }
        Ok(Some(Written { record, at }))
    }

    /// Writes `record` over the record of its workspace in one step, and
    /// syncs the directory. The caller holds the workspace's lifecycle lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when a step fails. The
    /// temporary file is removed after a failed step.
    #[cfg(test)]
    pub(crate) fn write(&self, record: &RunRecord, lock: &LifecycleLock) -> Result<(), PhaseError> {
        self.replace(record, lock).map_err(Unreplaced::into_error)
    }

    /// Writes `record` over the record of its workspace in one step, as
    /// [`replace_file`] does. The caller holds the workspace's lifecycle
    /// lock.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`replace_file`].
    pub(super) fn replace(
        &self,
        record: &RunRecord,
        _lock: &LifecycleLock,
    ) -> Result<(), Unreplaced> {
        let target = self.path(&record.workspace);
        let mut bytes = serde_json::to_vec_pretty(record).map_err(|error| {
            Unreplaced::Unchanged(PhaseError::StateUnwritable {
                path: target.clone(),
                source: io::Error::other(error),
            })
        })?;
        bytes.push(b'\n');
        secure_dir(&self.dir).map_err(Unreplaced::Unchanged)?;
        #[cfg(test)]
        WRITES.set(WRITES.get() + 1);
        replace_file(&target, &bytes)
    }

    /// Deletes the record of `workspace`. Deleting a record that does not
    /// exist succeeds. The caller holds the workspace's lifecycle lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when the record cannot be
    /// deleted.
    pub(crate) fn remove(
        &self,
        workspace: &WorkspaceId,
        _lock: &LifecycleLock,
    ) -> Result<(), PhaseError> {
        let path = self.path(workspace);
        match fs::remove_file(&path) {
            Ok(()) => self.sync_dir(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(PhaseError::StateUnwritable { path, source }),
        }
    }

    /// Takes the lifecycle lock of `workspace`. When another holder has
    /// it, it tries again every 5 ms until `wait` passes.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Busy`] when another holder keeps the lock for
    /// all of `wait`, and [`PhaseError::StateUnwritable`] when the lock
    /// file cannot be opened or locked.
    pub(crate) fn lock(
        &self,
        workspace: &WorkspaceId,
        wait: Duration,
    ) -> Result<LifecycleLock, PhaseError> {
        self.lock_unless(workspace, wait, &|| false)
    }

    /// Takes the lifecycle lock of `workspace` as [`RunStore::lock`] does,
    /// and stops waiting after the first failed try once `give_up` holds.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RunStore::lock`], and [`PhaseError::Busy`]
    /// when `give_up` holds while another holder keeps the lock.
    pub(crate) fn lock_unless(
        &self,
        workspace: &WorkspaceId,
        wait: Duration,
        give_up: &dyn Fn() -> bool,
    ) -> Result<LifecycleLock, PhaseError> {
        secure_dir(&self.dir)?;
        match take_lock(&self.lock_path(workspace), wait, give_up)? {
            Some(lock) => Ok(LifecycleLock { _lock: lock }),
            None => Err(PhaseError::Busy {
                workspace: workspace.clone(),
                waited: wait,
            }),
        }
    }

    /// Syncs the records directory, as [`sync_directory`] does.
    fn sync_dir(&self) -> Result<(), PhaseError> {
        sync_directory(&self.dir)
    }
}

#[cfg(test)]
std::thread_local! {
    /// How many times this thread wrote a record.
    pub(crate) static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
