//! The journal of a run, which writes each step of a start to the record. The
//! `ending` module beside it writes each step of a stop.

use std::time::{Duration, SystemTime};

use super::Unreplaced;
use super::runs::{LifecycleLock, RunStore};
use crate::clock::wall_now;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::record::ContainerId;
use crate::record::open::may_be_creating;
use crate::record::run::{
    ContainerEntry, EntryState, HostProcess, Launching, ObjectKey, PlanHash, Ready, RunRecord,
    Started, Unplanned,
};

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
    /// When the record that the journal opened was last written, or `None`
    /// when there was none. The journal's own writes leave it unchanged, so
    /// a long stop does not renew the wait for a container that Docker may
    /// still be creating.
    pub(super) opened: Option<SystemTime>,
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
        let (record, opened) = store
            .read_written(workspace)?
            .map(|written| (written.record, written.at))
            .unzip();
        Ok(Self {
            store,
            workspace: workspace.clone(),
            record,
            opened,
            lock,
        })
    }

    /// Returns the record, or `None` when the workspace has none.
    pub(crate) const fn record(&self) -> Option<&RunRecord> {
        self.record.as_ref()
    }

    /// Reports whether Docker may still be creating the container of
    /// `entry`, an entry of the record as this operation found it, when
    /// Docker does not list the container.
    pub(crate) fn may_be_creating(&self, entry: &ContainerEntry) -> bool {
        may_be_creating(entry, self.opened, wall_now())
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

    /// Writes the container entry of `process` of `app` back to planned
    /// with no id, before phase removes or replaces the container, and
    /// reports whether Docker may still be creating the container of an
    /// earlier `up`. An entry for which it may keeps its hash, so it stays
    /// open, and any other entry loses it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn container_launching(
        &mut self,
        app: &AppName,
        process: &ProcessName,
    ) -> Result<bool, PhaseError> {
        let creating = self.record.as_ref().is_some_and(|record| {
            record.containers.iter().any(|entry| {
                &entry.app == app && &entry.process == process && self.may_be_creating(entry)
            })
        });
        self.change_container(app, process, |entry| entry.launching(creating))?;
        Ok(creating)
    }

    /// Records that phase is about to ask Docker for the container of
    /// `process` of `app`, whose part of the plan has the hash `hash`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn container_asked(
        &mut self,
        app: &AppName,
        process: &ProcessName,
        hash: &PlanHash,
    ) -> Result<(), PhaseError> {
        self.change_container(app, process, |entry| entry.plan_hash = Some(hash.clone()))
    }

    /// Records that the container `id` of `process` of `app` runs and that
    /// phase waits for it to be ready. The entry has no hash until
    /// [`Journal::started`] writes it once the wait has ended, so when no
    /// operation sees the end of the wait, the next `up` replaces the
    /// container and waits for the new one.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn container_waits(
        &mut self,
        app: &AppName,
        process: &ProcessName,
        id: &ContainerId,
    ) -> Result<(), PhaseError> {
        self.change_container(app, process, |entry| {
            entry.state = EntryState::Running;
            entry.id = Some(id.clone());
            entry.plan_hash = None;
            entry.ready = None;
        })
    }

    /// Records that Docker made no container for `process` of `app` and
    /// makes none any more.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn container_not_made(
        &mut self,
        app: &AppName,
        process: &ProcessName,
    ) -> Result<(), PhaseError> {
        self.change_container(app, process, |entry| entry.plan_hash = None)
    }

    /// Changes the container entry of `process` of `app` as `change` says,
    /// and writes the record when that changed it.
    fn change_container(
        &mut self,
        app: &AppName,
        process: &ProcessName,
        change: impl FnOnce(&mut ContainerEntry),
    ) -> Result<(), PhaseError> {
        let key = ObjectKey::Container(app.clone(), process.clone());
        let mut record = self.current(&key)?;
        let entry = record
            .containers
            .iter_mut()
            .find(|entry| &entry.app == app && &entry.process == process)
            .ok_or_else(|| self.unplanned(&Unplanned(key)))?;
        change(entry);
        if self.record.as_ref() == Some(&record) {
            return Ok(());
        }
        self.commit(record)
    }

    /// Records the dependencies `depends` of `app` in place of earlier ones,
    /// as [`RunRecord::replace_depends`] says, and writes the record when
    /// that changed it.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when the record cannot be
    /// written.
    pub(crate) fn replace_depends(
        &mut self,
        app: &AppName,
        depends: &[AppName],
        reached: &[&ProcessName],
    ) -> Result<(), PhaseError> {
        let Some(mut record) = self.record.clone() else {
            return Ok(());
        };
        record.replace_depends(app, depends, reached);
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
