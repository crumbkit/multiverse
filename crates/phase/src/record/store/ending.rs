//! Writes each step of a stop to the record, and removes the record once
//! everything in it is stopped.

use std::slice;

use super::journal::Journal;
use crate::clock::wall_now;
use crate::error::PhaseError;
use crate::record::open::Creation;
use crate::record::run::{Ended, EntryState, ObjectKey, RunRecord};

impl Journal<'_> {
    /// Records that phase is about to stop or remove the object `key`.
    /// A stop request causes the end of a host process that phase stops,
    /// so its entry records the end as requested, as
    /// [`RunRecord::mark_stop_requested`] says. A container that Docker may
    /// still be creating and that is already recorded as stopping is not
    /// written again, because the time of the record's last write says how
    /// long phase has waited for it. A record written in the future is
    /// written once more, so the wait starts now.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn stopping(&mut self, key: &ObjectKey) -> Result<(), PhaseError> {
        self.stopping_all(slice::from_ref(key))
    }

    /// Records in one write that phase is about to stop or remove each
    /// object of `keys`, as [`Journal::stopping`] does for one. It writes
    /// nothing when no entry is to be written.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`], and then the record is
    /// written for none of `keys`.
    pub(crate) fn stopping_all(&mut self, keys: &[ObjectKey]) -> Result<(), PhaseError> {
        let Some(first) = keys.first() else {
            return Ok(());
        };
        let mut record = self.current(first)?;
        let mut any = false;
        for key in keys {
            if self.waits_for_creation(key, &record) {
                continue;
            }
            any = true;
            if matches!(key, ObjectKey::Process(..)) {
                record
                    .mark_stop_requested(key)
                    .map_err(|unplanned| self.unplanned(&unplanned))?;
            }
            record
                .set_state(key, EntryState::Stopping)
                .map_err(|unplanned| self.unplanned(&unplanned))?;
        }
        if any { self.commit(record) } else { Ok(()) }
    }

    /// Reports whether `record` names the container `key` as stopping while
    /// Docker may still be creating it, since a time that is not in the
    /// future.
    fn waits_for_creation(&self, key: &ObjectKey, record: &RunRecord) -> bool {
        let ObjectKey::Container(app, process) = key else {
            return false;
        };
        self.opened.is_some_and(|opened| opened <= wall_now())
            && record.containers.iter().any(|entry| {
                &entry.app == app
                    && &entry.process == process
                    && entry.state == EntryState::Stopping
                    && entry.creation() == Creation::Asked
            })
    }

    /// Records that the host process `key` ended as `ended`, and that its
    /// keeper is about to stop what is left of its group.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn ending(&mut self, key: &ObjectKey, ended: Ended) -> Result<(), PhaseError> {
        self.change(key, EntryState::Stopping, ended)
    }

    /// Records that phase checked that the object `key` is gone.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn stopped(&mut self, key: &ObjectKey) -> Result<(), PhaseError> {
        self.stopped_all(slice::from_ref(key))
    }

    /// Records in one write that phase checked that each object of `keys`
    /// is gone. It writes nothing when `keys` is empty.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`], and then the record is
    /// written for none of `keys`.
    pub(crate) fn stopped_all(&mut self, keys: &[ObjectKey]) -> Result<(), PhaseError> {
        let Some(first) = keys.first() else {
            return Ok(());
        };
        let mut record = self.current(first)?;
        for key in keys {
            record
                .set_state(key, EntryState::Stopped)
                .map_err(|unplanned| self.unplanned(&unplanned))?;
        }
        self.commit(record)
    }

    /// Records that the host process `key` ended as `ended`, and that its
    /// group is gone.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn stopped_after(
        &mut self,
        key: &ObjectKey,
        ended: Ended,
    ) -> Result<(), PhaseError> {
        self.change(key, EntryState::Stopped, ended)
    }

    /// Forgets the completion of the oneshot `key`, as
    /// [`RunRecord::clear_completion`] says, and reports whether it held
    /// one. A record that held none is left as it is on disk.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::started`].
    pub(crate) fn clear_completion(&mut self, key: &ObjectKey) -> Result<bool, PhaseError> {
        let mut record = self.current(key)?;
        let cleared = record
            .clear_completion(key)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        if cleared {
            self.commit(record)?;
        }
        Ok(cleared)
    }

    /// Deletes the record as [`Journal::finish`] does, unless a host
    /// process's entry records an end that no stop request caused, which
    /// `status` shows as exited until `down` or a later start, and reports
    /// whether it deleted it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Journal::finish`].
    pub(crate) fn finish_keeping_exits(&mut self) -> Result<bool, PhaseError> {
        if self.record.as_ref().is_some_and(RunRecord::holds_an_exit) {
            return Ok(false);
        }
        self.finish()
    }

    /// Deletes the record when every object in it is stopped, apart from
    /// volumes that outlive the run, and reports whether it did.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when the record cannot be
    /// deleted.
    pub(crate) fn finish(&mut self) -> Result<bool, PhaseError> {
        match &self.record {
            Some(record) if record.all_stopped() => {
                self.store.remove(&self.workspace, &self.lock)?;
                self.record = None;
                Ok(true)
            }
            Some(_) => Ok(false),
            None => Ok(true),
        }
    }

    /// Sets the state of the host process `key` to `state` and its end to
    /// `ended`, and writes the record.
    fn change(
        &mut self,
        key: &ObjectKey,
        state: EntryState,
        ended: Ended,
    ) -> Result<(), PhaseError> {
        let mut record = self.current(key)?;
        record
            .set_state(key, state)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        record
            .set_ended(key, ended)
            .map_err(|unplanned| self.unplanned(&unplanned))?;
        self.commit(record)
    }
}
