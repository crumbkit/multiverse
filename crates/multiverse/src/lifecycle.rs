//! The order of a destructive command: lock the workspace's name, read its
//! records again, compare them with what the person confirmed, and only then
//! stop, delete or write.

use crate::archive::{Archive, ArchiveState, Archives, StoppedRestore};
use crate::error::Error;
use crate::health::{Rebuilt, rebuilt};
use crate::name::WorkspaceName;
use crate::phase_plan::secrets::KeychainPlace;
use crate::record::Workspace;
use crate::runs::{DownOutcome, DownResult, Needed, Runs, WorkspaceLock};
use crate::workspaces::{Allow, Mode, Removal, RemovalOutcome, RemovalPlan, Workspaces};

mod archive;
mod earlier;
mod expiry;
mod merged;
mod outcome;
mod repair;
#[cfg(test)]
mod tests;
mod unfinished;

pub use expiry::{Expired, ExpiryRecords, Unexpired};
pub use outcome::{
    ArchiveDeleted, Archived, Finish, FinishDone, Finished, RemovalDone, RemoveAsked, Removed,
    RepairDone, Repairing, Restoration, RetireDone, VolumesAsked,
};
pub use unfinished::{Leftovers, RemovalStep, UnfinishedRemoval};

/// The destructive commands of one workspace store, each of which holds the
/// workspace's lock from its last check to its last write.
#[derive(Debug)]
pub struct Lifecycle<'a, B> {
    /// The workspaces and their records.
    workspaces: &'a Workspaces<B>,
    /// The archives and their records.
    archives: &'a Archives,
    /// The run files and the lock of each workspace.
    runs: &'a Runs,
    /// The check for a process outside phase that works in a workspace.
    in_use: InUse,
    /// The deletion of a workspace's generated and saved secrets.
    forget: Forget,
}

/// Deletes the Keychain items of the workspace whose stable id it is
/// given, from the Keychain that the run files name with
/// [`Runs::with_keychain`], such as [`crate::forget_keychain`], and returns
/// how many it deleted.
pub type Forget = fn(&KeychainPlace, &phase::WorkspaceId) -> Result<usize, Error>;

/// The deletion of a [`Lifecycle`] that its caller gave none: no secret is
/// deleted.
const fn keep(_place: &KeychainPlace, _id: &phase::WorkspaceId) -> Result<usize, Error> {
    Ok(0)
}

/// Returns why a process outside phase keeps `workspace` from being
/// archived or removed, or `None` when no such process works in it.
pub type InUse = fn(&Workspace) -> Result<Option<String>, Error>;

/// The in-use check of a [`Lifecycle`] that its caller gave none: no process
/// outside phase keeps the workspace.
const fn nobody(_workspace: &Workspace) -> Result<Option<String>, Error> {
    Ok(None)
}

impl<'a, B> Lifecycle<'a, B> {
    /// Returns the destructive commands of `workspaces` and `archives`,
    /// whose run files and locks `runs` holds. An archive or a
    /// removal checks no process outside phase until
    /// [`Lifecycle::with_in_use`] gives it the check, and a removal deletes
    /// no secret until [`Lifecycle::with_forget`] gives it the deletion.
    #[must_use]
    pub const fn new(
        workspaces: &'a Workspaces<B>,
        archives: &'a Archives,
        runs: &'a Runs,
    ) -> Self {
        Self {
            workspaces,
            archives,
            runs,
            in_use: nobody,
            forget: keep,
        }
    }

    /// Returns these commands with `forget` as the deletion of a removed
    /// workspace's generated and saved secrets, such as
    /// [`crate::forget_keychain`]. A removal calls it after it stops the
    /// units and before it deletes the checkouts and the record, and an
    /// archive's deletion calls it before it deletes the archive's record,
    /// unless a live workspace has the archive's stable id.
    #[must_use]
    pub const fn with_forget(mut self, forget: Forget) -> Self {
        self.forget = forget;
        self
    }

    /// Returns these commands with `in_use` as the check for a process
    /// outside phase that works in the workspace of an archive or a removal.
    #[must_use]
    pub const fn with_in_use(mut self, in_use: InUse) -> Self {
        self.in_use = in_use;
        self
    }
}

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Removes the workspace that `confirmed` planned. It takes the lock of
    /// the workspace's name, reads the record again, and compares it with
    /// `confirmed` before it stops or deletes anything. Then it stops the
    /// units, deletes the workspace's generated and saved secrets, deletes
    /// the checkouts and the record, deletes the run files, and deletes the
    /// directory of its service data, and
    /// it holds the lock through the last deletion. A step that fails after
    /// the record is gone ends the removal with [`Removed::Unfinished`],
    /// which names what remains for `mxv repair --orphans`.
    ///
    /// The record that differs from the confirmed one, running units that
    /// `asked` did not allow, and a process outside phase that works in the
    /// workspace when `asked` is not forced
    /// each end the removal before the first stop.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, the error of the deletion of the secrets, such as
    /// [`Error::KeychainRefused`], and the errors of [`Workspaces::remove`]
    /// and of the stop. The steps
    /// before a failure stay done, the record stays, and the lock is
    /// released, so the command can run again.
    pub fn remove(&self, confirmed: Removal, asked: &RemoveAsked) -> Result<Removed, Error> {
        let name = &confirmed.workspace.name;
        let lock = self.runs.lock(name)?;
        let Some(record) = self.workspaces.store.read(name)? else {
            return Ok(Removed::Unchanged);
        };
        if record != confirmed.workspace {
            return Ok(Removed::Changed);
        }
        let running = self.runs.running(&record)?;
        if !running.is_empty() && !asked.force {
            return Ok(Removed::Running(running));
        }
        if !asked.force
            && let Some(reason) = (self.in_use)(&record)?
        {
            return Ok(Removed::InUse(reason));
        }
        if !running.is_empty() {
            let outcome = self.runs.down(&lock, &record, None, &[], Needed::Stop)?;
            if let DownOutcome::Down(results) = outcome {
                for result in results {
                    if let DownResult::Unstoppable(unstoppable) = result {
                        return Ok(Removed::Unstoppable(unstoppable));
                    }
                }
            }
        }
        (self.workspaces.checkpoint)("stopped")?;
        // The secrets go before the record, so a Keychain that refuses
        // keeps the record, and the removal can run again.
        let secrets = match &record.id {
            Some(id) => (self.forget)(self.runs.keychain(), id)?,
            None => 0,
        };
        let removal = match self.workspaces.remove(confirmed)? {
            RemovalOutcome::Done(removal) => removal,
            RemovalOutcome::Changed(RemovalPlan::NotFound) => return Ok(Removed::Unchanged),
            RemovalOutcome::Changed(plan) => return Ok(Removed::Refused(plan)),
        };
        Ok(self.delete_rest(removal, secrets))
    }

    /// Removes the workspace `name` without a confirmation prompt (e.g. when
    /// `--yes` is passed). Takes the workspace lock once, checks running units
    /// and outside processes once, plans the removal once under the lock, and
    /// executes it without re-planning.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, the errors of [`Workspaces::plan_removal`], the
    /// deletion of secrets, stopping units, and deleting the workspace.
    pub fn remove_yes(
        &self,
        name: &WorkspaceName,
        allow: Allow,
        asked: &RemoveAsked,
    ) -> Result<Removed, Error> {
        let lock = self.runs.lock(name)?;
        let Some(record) = self.workspaces.store.read(name)? else {
            return Ok(Removed::Unchanged);
        };
        let running = self.runs.running(&record)?;
        if !running.is_empty() && !asked.force {
            return Ok(Removed::Running(running));
        }
        if !asked.force
            && let Some(reason) = (self.in_use)(&record)?
        {
            return Ok(Removed::InUse(reason));
        }
        let removal = match self.workspaces.plan_removal(name, allow)? {
            RemovalPlan::Ready(removal) => removal,
            RemovalPlan::NotFound => return Ok(Removed::Unchanged),
            refused @ (RemovalPlan::Dirty { .. }
            | RemovalPlan::IgnoredFiles { .. }
            | RemovalPlan::Unpushed { .. }
            | RemovalPlan::Stashed { .. }
            | RemovalPlan::Unowned { .. }) => return Ok(Removed::Refused(refused)),
        };
        if !running.is_empty() {
            let outcome = self.runs.down(&lock, &record, None, &[], Needed::Stop)?;
            if let DownOutcome::Down(results) = outcome {
                for result in results {
                    if let DownResult::Unstoppable(unstoppable) = result {
                        return Ok(Removed::Unstoppable(unstoppable));
                    }
                }
            }
        }
        (self.workspaces.checkpoint)("stopped")?;
        // The secrets go before the record, so a Keychain that refuses
        // keeps the record, and the removal can run again.
        let secrets = match &record.id {
            Some(id) => (self.forget)(self.runs.keychain(), id)?,
            None => 0,
        };
        let removal = self.workspaces.delete_planned(removal)?;
        Ok(self.delete_rest(removal, secrets))
    }

    /// Deletes the archive that `confirmed` is. It takes the lock of the
    /// archive's name and calls [`Lifecycle::delete_archive_held`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of [`Lifecycle::delete_archive_held`].
    pub fn delete_archive(
        &self,
        confirmed: &Archive,
        asked: &VolumesAsked,
    ) -> Result<ArchiveDeleted, Error> {
        let lock = self.runs.lock(&confirmed.name)?;
        self.delete_archive_held(&lock, confirmed, asked)
    }

    /// Deletes the archive that `confirmed` is, for a caller that holds the
    /// lock of its name as `lock`, because a second lock of one name in one
    /// process waits and fails with [`Error::Busy`]. It reads the archive of
    /// the name again, and deletes nothing unless that is `confirmed`'s
    /// archive, with the same id, and finished. It deletes nothing either
    /// while a move of the archive to a dated name is half done, and returns
    /// [`ArchiveDeleted::HalfMoved`].
    ///
    /// Deletes the workspace's generated and saved secrets through the
    /// deletion that [`Lifecycle::with_forget`] gave, its service data, the
    /// pins and the record, in that order, so the record that holds the
    /// stable id stays until the secrets and service data are gone, and a
    /// failure can be tried again.
    /// The secrets and service data stay when a live workspace has the
    /// archive's stable id, as after a restore that left its archive's
    /// record, because they are that workspace's. An archive that holds the
    /// mark of a restore that died, with no workspace of the name, has what
    /// that restore made deleted before its record goes, because the mark
    /// goes with the record.
    /// [`Workspaces::stopped_restore`] decides what that is again here, and
    /// when it names a directory or a branch that `asked` did not, nothing is
    /// deleted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of
    /// `confirmed`'s name. Returns
    /// [`Error::StoppedRestoreHoldsOtherFiles`], before it deletes
    /// anything, when the archive holds the mark of a stopped restore whose
    /// directory holds an entry that the mark does not account for, as
    /// [`Workspaces::stopped_restore`] says. Returns the errors of the
    /// archive's record, of the deletion of the secrets, such as
    /// [`Error::KeychainRefused`], which keeps the archive, and of
    /// [`Workspaces::remove_archive`]; when one of those fails, the
    /// deletions before it stay done.
    pub fn delete_archive_held(
        &self,
        lock: &WorkspaceLock,
        confirmed: &Archive,
        asked: &VolumesAsked,
    ) -> Result<ArchiveDeleted, Error> {
        lock.check(&confirmed.name)?;
        let Some(archive) = self.archives.read(&confirmed.name)? else {
            return Ok(ArchiveDeleted::Unchanged);
        };
        if archive.id != confirmed.id || archive.state != ArchiveState::Archived {
            return Ok(ArchiveDeleted::Changed);
        }
        if let Some(other) = self.archives.other_half(&archive)? {
            return Ok(ArchiveDeleted::HalfMoved(Box::new(other)));
        }
        // A stopped restore whose directory holds the person's files, or
        // that left more than the question named, ends the deletion before
        // anything is deleted.
        let stopped = self.workspaces.stopped_restore(&archive)?;
        if !asked.stopped.covers(&stopped) {
            return Ok(ArchiveDeleted::Changed);
        }
        // The record holds the only copy of the stable id, so the secrets
        // and the service data go before it, and a Keychain that refuses
        // keeps the archive. An archive runs no unit, so nothing has its
        // cluster open.
        let (mut services, mut secrets) = (None, 0);
        if let Some(id) = &archive.workspace_id
            && self.workspace_in_use(&archive)?.is_none()
        {
            secrets = (self.forget)(self.runs.keychain(), id)?;
            services = self.runs.delete_service_data(id)?;
        }
        (self.workspaces.checkpoint)("services")?;
        // A restore that died leaves what its mark lists, and the mark goes
        // with the record, so it is undone first. A workspace that holds the
        // name means the restore finished, and the mark is stale.
        let mut archive = archive;
        let mut undone = StoppedRestore::nothing();
        if archive.restoring.is_some() && self.workspaces.store.read(&archive.name)?.is_none() {
            self.workspaces.undo_stopped_restore(
                self.archives,
                &mut archive,
                &stopped,
                &mut undone,
            )?;
        }
        let mut removed = self
            .workspaces
            .remove_archive(self.archives, archive, Mode::Change)?;
        removed.services = services;
        removed.secrets = secrets;
        removed.stopped = undone;
        Ok(ArchiveDeleted::Done(Box::new(removed)))
    }

    /// Returns the name of the live workspace that has the stable id of
    /// `archive`, because its service data and secrets are then that
    /// workspace's. A workspace whose directories are partly gone counts
    /// too, so its data stays until `mxv remove` removes it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the workspace records cannot
    /// be read.
    pub fn workspace_in_use(&self, archive: &Archive) -> Result<Option<WorkspaceName>, Error> {
        let live = self.workspaces.store.list()?.workspaces;
        Ok(live
            .iter()
            .find(|workspace| rebuilt(archive, workspace) != Rebuilt::Unrelated)
            .map(|workspace| workspace.name.clone()))
    }
}
