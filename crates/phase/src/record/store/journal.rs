//! The journal of a run, which writes each step of a start to the record. The
//! `ending` module beside it writes each step of a stop.

use std::time::Duration;

use super::Unreplaced;
use super::runs::{LifecycleLock, RunStore};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::record::run::{HostProcess, Launching, ObjectKey, Ready, RunRecord, Started, Unplanned};

/// The write-ahead journal of one workspace's run, which the engine keeps
/// while it starts or stops objects. It holds the workspace's lifecycle
/// lock, and it writes the record before each step that the record's new
/// state describes:
///
/// - [`Journal::plan`] before phase creates anything;
/// - [`Journal::started`] as each object starts;
/// - [`Journal::stopping`] before phase stops or removes an object;
/// - [`Journal::stopped`] only after phase has checked that it is gone.
///
/// A crash at any point therefore leaves a record that names everything
/// that may be running.
#[derive(Debug)]
pub(crate) struct Journal<'s> {
    /// The store.
    pub(super) store: &'s RunStore,
    /// The workspace.
    pub(super) workspace: WorkspaceId,
    /// The record as it is on disk, or `None` when there is none.
    pub(super) record: Option<RunRecord>,
    /// The workspace's lifecycle lock.
    pub(super) lock: LifecycleLock,
}

impl<'s> Journal<'s> {
    /// Takes the lifecycle lock of `workspace`, waiting at most `wait`, and
    /// reads its record.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RunStore::lock`] and [`RunStore::read`].
    pub(crate) fn open(
        store: &'s RunStore,
        workspace: &WorkspaceId,
        wait: Duration,
    ) -> Result<Self, PhaseError> {
        let lock = store.lock(workspace, wait)?;
        Self::locked(store, workspace, lock)
    }

    /// Takes the lifecycle lock of `workspace` as [`RunStore::lock_unless`]
    /// does, and reads its record.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RunStore::lock_unless`] and
    /// [`RunStore::read`].
    pub(crate) fn open_unless(
        store: &'s RunStore,
        workspace: &WorkspaceId,
        wait: Duration,
        give_up: &dyn Fn() -> bool,
    ) -> Result<Self, PhaseError> {
        let lock = store.lock_unless(workspace, wait, give_up)?;
        Self::locked(store, workspace, lock)
    }

    /// Returns the journal of `workspace` that holds `lock`, with its
    /// record read.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RunStore::read`].
    fn locked(
        store: &'s RunStore,
        workspace: &WorkspaceId,
        lock: LifecycleLock,
    ) -> Result<Self, PhaseError> {
        let record = store.read(workspace)?;
        Ok(Self {
            store,
            workspace: workspace.clone(),
            record,
            lock,
        })
    }

    /// Returns the record, or `None` when the workspace has none.
    pub(crate) const fn record(&self) -> Option<&RunRecord> {
        self.record.as_ref()
    }

    /// Records the objects of `planned`, each in the planned state, before
    /// phase creates any of them. An object that the record already names
    /// keeps its state.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when the record cannot be
    /// written.
    pub(crate) fn plan(&mut self, planned: RunRecord) -> Result<(), PhaseError> {
        let mut record = self
            .record
            .clone()
            .unwrap_or_else(|| RunRecord::new(self.workspace.clone(), planned.plan_hash.clone()));
        record.merge(planned);
        self.commit(record)
    }

    /// Records that the object `key` started, as `started` describes.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Unplanned`] when the record does not name
    /// `key`, and [`PhaseError::StateUnwritable`] when the record cannot be
    /// written.
    pub(crate) fn started(&mut self, key: &ObjectKey, started: Started) -> Result<(), PhaseError> {
        let mut record = self.current(key)?;
        record
            .mark_started(key, started)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        self.commit(record)
    }

    /// Records a keeper's restart, as [`RunRecord::mark_restarted`] says.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn restarted(
        &mut self,
        key: &ObjectKey,
        host: HostProcess,
        restarts: u32,
        log_start: u64,
    ) -> Result<(), PhaseError> {
        let mut record = self.current(key)?;
        record
            .mark_restarted(key, host, restarts, log_start)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        self.commit(record)
    }

    /// Records that phase observed the host process or container `key`
    /// ready, as `ready` says.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn ready(&mut self, key: &ObjectKey, ready: Ready) -> Result<(), PhaseError> {
        let mut record = self.current(key)?;
        record
            .mark_ready(key, ready)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        self.commit(record)
    }

    /// Writes the keeper and the entry of `process` of `app` back to
    /// planned with no process, with what `launching` holds, before phase
    /// launches the process again.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn launching(
        &mut self,
        app: &AppName,
        process: &ProcessName,
        launching: &Launching,
    ) -> Result<(), PhaseError> {
        let key = ObjectKey::Process(app.clone(), process.clone());
        let mut record = self.current(&key)?;
        record
            .mark_launching(app, process, launching)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        self.commit(record)
    }

    /// Writes the container entries of `processes` of `app` back to
    /// planned with no id, as [`RunRecord::mark_container_launching`]
    /// says, before phase starts their containers again.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn containers_launching(
        &mut self,
        app: &AppName,
        processes: &[ProcessName],
    ) -> Result<(), PhaseError> {
        let Some(first) = processes.first() else {
            return Ok(());
        };
        let mut record = self.current(&ObjectKey::Container(app.clone(), first.clone()))?;
        for process in processes {
            record
                .mark_container_launching(app, process)
                .map_err(|unplanned| self.unplanned(&unplanned))?;
        }
        if self.record.as_ref() == Some(&record) {
            return Ok(());
        }
        self.commit(record)
    }

    /// Removes the entries of `apps` that phase planned and never tried to
    /// start, as [`RunRecord::forget_unstarted`] says.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when the record cannot be
    /// written.
    pub(crate) fn forget_unstarted(&mut self, apps: &[AppName]) -> Result<(), PhaseError> {
        let Some(mut record) = self.record.clone() else {
            return Ok(());
        };
        record.forget_unstarted(apps);
        if self.record.as_ref() == Some(&record) {
            return Ok(());
        }
        self.commit(record)
    }

    /// Returns a copy of the record to change, or the error of a missing
    /// one.
    pub(super) fn current(&self, key: &ObjectKey) -> Result<RunRecord, PhaseError> {
        self.record
            .clone()
            .ok_or_else(|| self.unplanned(&Unplanned(key.clone())))
    }

    /// Writes `record` and keeps it as the record on disk.
    ///
    /// When the directory sync fails after the rename, the file already
    /// holds `record`, so the journal keeps `record` in memory too and
    /// returns the error. An operation that then stops what it started
    /// writes its next changes over `record`, never over the record before
    /// it.
    pub(super) fn commit(&mut self, record: RunRecord) -> Result<(), PhaseError> {
        match self.store.replace(&record, &self.lock) {
            Ok(()) => {
                self.record = Some(record);
                Ok(())
            }
            Err(Unreplaced::Unsynced(error)) => {
                self.record = Some(record);
                Err(error)
            }
            Err(Unreplaced::Unchanged(error)) => Err(error),
        }
    }

    /// Returns the error of a change to an object the record does not
    /// name.
    pub(super) fn unplanned(&self, unplanned: &Unplanned) -> PhaseError {
        PhaseError::Unplanned {
            workspace: self.workspace.clone(),
            object: unplanned.0.to_string(),
        }
    }
}
