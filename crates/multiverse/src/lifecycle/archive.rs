//! Archiving a workspace, finishing its archive and restoring it, each under
//! the lock of the workspace's name.

use super::earlier::allows;
use super::{
    Archived, Finish, FinishDone, Finished, Lifecycle, Restoration, RetireDone, VolumesAsked,
};
use crate::archive::{
    Archive, ArchiveOptions, ArchiveOutcome, ArchivePlan, ArchivePlanned, RestoreOutcome,
    RestorePlan, RestorePlanned, StoppedRestore, Unrestored,
};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::runs::{DownOutcome, DownResult, Needed, Volumes, WorkspaceLock};
use crate::workspaces::Mode;
#[cfg(doc)]
use crate::workspaces::Workspaces;

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Plans the archive of the workspace `name`. It takes the lock of the
    /// name, plans in [`Mode::Change`] and drops the lock before it returns,
    /// so no lock is held while the person answers the question.
    ///
    /// The plan needs the lock because it puts a checkout that an earlier
    /// run moved aside back into its place, which would undo the move of
    /// another archive of the name that holds the lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of [`Workspaces::plan_archive`].
    pub fn plan_archive(
        &self,
        name: &WorkspaceName,
        options: ArchiveOptions,
    ) -> Result<ArchivePlanned, Error> {
        let _lock = self.runs.lock(name)?;
        self.workspaces
            .plan_archive(self.archives, name, options, Mode::Change)
    }

    /// Archives the workspace that `confirmed` planned. It takes the lock of
    /// the workspace's name and plans again with
    /// [`Workspaces::plan_archive`], which does not lock, before it stops or
    /// deletes anything:
    ///
    /// - A plan that refuses, or that finds the archive finished, ends the
    ///   run with that answer.
    /// - A plan that finds the checkouts retired and the workspace's record
    ///   gone finishes the archive of the confirmed workspace.
    /// - A workspace of the name whose id is not the confirmed one, such as
    ///   one that a removal and a new workspace made while the question was
    ///   open, ends the run with [`Archived::Changed`].
    /// - A unit that runs and that `asked` did not name, and a docker volume
    ///   that `asked` did not name, end the run with [`Archived::Changed`]
    ///   before the first stop.
    /// - A path that only a repository's `mxv.toml` declares disposable, an
    ///   item that `force` loses, and a warning, each of which `confirmed`
    ///   does not hold, end the run with [`Archived::Changed`] when `asked`
    ///   has [`VolumesAsked::as_planned`].
    /// - An earlier archive of the name that would take another dated name
    ///   than `confirmed` says, or that `confirmed` does not name, ends the
    ///   run with [`Archived::Changed`] too.
    /// - A workspace that no longer holds what `asked` says with
    ///   [`VolumesAsked::while_merged`] ends the run with
    ///   [`Archived::ChangedSinceMerged`]. The run compares again after the
    ///   in-use check, right before it retires the checkouts.
    ///
    /// Then it moves the earlier archive that `confirmed` names to its dated
    /// name, whose lock it holds too, stops the units, runs the in-use check,
    /// retires the
    /// checkouts and finishes the archive, and it holds the lock through the
    /// last write. When [`Workspaces::archive`] refuses before it deleted
    /// any checkout, it abandons the archive under the same lock, as
    /// `mxv repair` does, and returns the refusal.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of the plan, the archive, the run
    /// files and docker. The steps before a failure stay done, and the lock
    /// is released, so the command can run again.
    pub fn archive(
        &self,
        mut confirmed: ArchivePlan,
        asked: &VolumesAsked,
    ) -> Result<Archived, Error> {
        let name = confirmed.removal.workspace.name.clone();
        let (lock, _dated) = self.lock_with_earlier(&name, confirmed.earlier.as_ref())?;
        // Whether containers ran is read again under the lock, because a
        // unit that started after the question may have started some.
        confirmed.options.containers_ran = self.runs.containers_ran(&name);
        let plan = match self.workspaces.plan_archive(
            self.archives,
            &name,
            confirmed.options,
            Mode::Change,
        )? {
            ArchivePlanned::Ready(plan) => *plan,
            ArchivePlanned::Unchanged(archive) => return Ok(Archived::Unchanged(archive)),
            ArchivePlanned::Refused(refusal) => return Ok(Archived::Refused(refusal)),
            ArchivePlanned::Finish(mut archive) => {
                if archive.workspace_id != confirmed.removal.workspace.id {
                    return Ok(Archived::Changed);
                }
                let Some(finish) = self.finish_held(&lock, &mut archive, asked)? else {
                    return Ok(Archived::Changed);
                };
                return Ok(Archived::Finished(Box::new(FinishDone {
                    archive: *archive,
                    finish,
                })));
            }
        };
        if asked.planned_only && gained(&confirmed, &plan) {
            return Ok(Archived::Changed);
        }
        // The checkouts are compared with this plan once they have moved, so
        // what appears after it ends the archive.
        confirmed.not_restored = plan.not_restored;
        let workspace = plan.removal.workspace;
        if workspace.id != confirmed.removal.workspace.id
            || !allows(confirmed.earlier.as_ref(), plan.earlier.as_ref())
        {
            return Ok(Archived::Changed);
        }
        confirmed.earlier = plan.earlier;
        if let Some(change) = self.changed_since_merged(&workspace, asked)? {
            return Ok(Archived::ChangedSinceMerged(change));
        }
        let running = self.runs.running(&workspace)?;
        if running.iter().any(|unit| !asked.units.contains(unit)) {
            return Ok(Archived::Changed);
        }
        let volumes = if asked.volumes.is_empty() && !asked.every_volume {
            None
        } else {
            let volumes = self.runs.volumes(&workspace)?;
            if unnamed(&volumes, &asked.volumes) {
                return Ok(Archived::Changed);
            }
            Some(volumes)
        };
        let earlier = self.move_earlier(&mut confirmed)?;
        if !running.is_empty() {
            let outcome = self.runs.down(&lock, &workspace, None, &[], Needed::Stop)?;
            if let DownOutcome::Down(results) = outcome {
                for result in results {
                    if let DownResult::Unstoppable(unstoppable) = result {
                        return Ok(Archived::Unstoppable(unstoppable));
                    }
                }
            }
        }
        if let Some(reason) = (self.in_use)(&workspace)? {
            return Ok(Archived::InUse(reason));
        }
        if let Some(change) = self.changed_since_merged(&workspace, asked)? {
            return Ok(Archived::ChangedSinceMerged(change));
        }
        let (mut archive, removal, disposable, late) =
            match self.workspaces.archive(self.archives, confirmed)? {
                ArchiveOutcome::Retired {
                    archive,
                    removal,
                    disposable,
                    late,
                } => (*archive, *removal, disposable, late),
                ArchiveOutcome::Refused(refusal) => {
                    self.abandon_refused(&name);
                    return Ok(Archived::Refused(refusal));
                }
            };
        let finish = self.finish_archive(&mut archive, volumes)?;
        Ok(Archived::Done(Box::new(RetireDone {
            removal,
            disposable,
            late,
            earlier,
            finished: FinishDone { archive, finish },
        })))
    }

    /// Returns what changed in `workspace` since the check that found its
    /// change merged, or `None` when nothing did or when `asked` names no
    /// such check.
    fn changed_since_merged(
        &self,
        workspace: &Workspace,
        asked: &VolumesAsked,
    ) -> Result<Option<String>, Error> {
        match &asked.merged {
            Some(tips) => self.workspaces.changed_since(workspace, tips),
            None => Ok(None),
        }
    }

    /// Abandons the archive of `name` that [`Workspaces::archive`] refused,
    /// when it deleted no checkout, so a refusal leaves no archive record,
    /// pins or tar, and the workspace is live again. The caller holds the
    /// lock of `name`. The refusal is the answer whatever this does, so a
    /// failure is dropped: it leaves the archive for `mxv repair`, which
    /// `mxv list` names.
    fn abandon_refused(&self, name: &WorkspaceName) {
        if let Ok(Some(archive)) = self.archives.read(name) {
            drop(
                self.workspaces
                    .abandon_archive(self.archives, archive, Mode::Change),
            );
        }
    }

    /// Finishes the archive that `confirmed` is, whose workspace is gone. It
    /// takes the lock of the archive's name, plans the archive again, and
    /// finishes the archive of the name only when that is `confirmed`'s
    /// archive. It deletes the docker volumes that `asked` names, and
    /// refuses with [`Finished::Changed`] when docker holds a volume of the
    /// archive that `asked` did not name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of the plan, the run files and
    /// docker. The steps before a failure stay done.
    pub fn finish(&self, confirmed: &Archive, asked: &VolumesAsked) -> Result<Finished, Error> {
        let lock = self.runs.lock(&confirmed.name)?;
        // A plan that finds the archive finishable reads nothing but
        // records, so it needs no put back and runs as a dry run.
        let planned = self.workspaces.plan_archive(
            self.archives,
            &confirmed.name,
            ArchiveOptions::default(),
            Mode::DryRun,
        )?;
        match planned {
            ArchivePlanned::Finish(mut archive) if archive.id == confirmed.id => {
                match self.finish_held(&lock, &mut archive, asked)? {
                    Some(finish) => Ok(Finished::Done(Box::new(FinishDone {
                        archive: *archive,
                        finish,
                    }))),
                    None => Ok(Finished::Changed),
                }
            }
            ArchivePlanned::Unchanged(archive) if archive.id == confirmed.id => {
                Ok(Finished::Unchanged(archive))
            }
            ArchivePlanned::Refused(refusal) => Ok(Finished::Refused(refusal)),
            ArchivePlanned::Finish(_) | ArchivePlanned::Unchanged(_) | ArchivePlanned::Ready(_) => {
                Ok(Finished::Changed)
            }
        }
    }

    /// Finishes `archive`, whose workspace is gone, for a caller that holds
    /// the lock of its name as `lock`, because a second lock of one name in
    /// one process waits and fails with [`Error::Busy`]. It deletes the run
    /// files and, when `asked` names docker volumes, the volumes of the
    /// archive, and then marks `archive` finished. It returns `None` and
    /// deletes nothing when docker holds a volume of the archive that
    /// `asked` did not name. With no volume asked and no
    /// [`VolumesAsked::as_planned`] for every volume, it reads no volume.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of
    /// `archive`'s name, and the errors of the run files, docker and the
    /// archive's record. The steps before a failure stay done, and the
    /// archive stays retired.
    pub(crate) fn finish_held(
        &self,
        lock: &WorkspaceLock,
        archive: &mut Archive,
        asked: &VolumesAsked,
    ) -> Result<Option<Finish>, Error> {
        lock.check(&archive.name)?;
        let volumes =
            match archive.workspace_id.as_ref().filter(|_| {
                archive.containers_ran && (asked.every_volume || !asked.volumes.is_empty())
            }) {
                Some(id) => {
                    let volumes = self.runs.archived_volumes(id)?;
                    if unnamed(&volumes, &asked.volumes) {
                        return Ok(None);
                    }
                    Some(volumes)
                }
                None => None,
            };
        self.finish_archive(archive, volumes).map(Some)
    }

    /// Deletes the run files of `archive`'s workspace and `volumes`, and
    /// marks `archive` finished, in that order, so the archive stays
    /// retired until the volumes are gone and a failure can be tried again.
    fn finish_archive(
        &self,
        archive: &mut Archive,
        volumes: Option<Volumes>,
    ) -> Result<Finish, Error> {
        let held = self
            .runs
            .forget(&archive.name, archive.workspace_id.as_ref())?;
        (self.workspaces.checkpoint)("forgotten")?;
        let mut names = Vec::new();
        if let Some(volumes) = volumes {
            names = volumes.names();
            if !volumes.is_empty() {
                self.runs.delete_volumes(volumes)?;
            }
        }
        (self.workspaces.checkpoint)("volumes")?;
        self.workspaces.finish_archive(self.archives, archive)?;
        Ok(Finish {
            volumes: names,
            held,
        })
    }

    /// Restores the archive that `confirmed` planned. It takes the lock of
    /// the archive's name and plans the restore again. A plan that names
    /// another archive than the confirmed one, or a directory of a stopped
    /// restore that the confirmed one does not name, ends the run with
    /// [`Restoration::Changed`], and a name that a workspace holds again
    /// ends it with [`Restoration::Unchanged`], before anything is deleted
    /// or built.
    /// Then it rebuilds the workspace, writes its record and deletes the
    /// archive, and it holds the lock through the last write.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of the plan and of
    /// [`Workspaces::restore`]. A failure deletes what the run made and
    /// keeps the archive. One after the run deleted the directory of an
    /// earlier restore returns [`Restoration::Unrestored`] instead.
    pub fn restore(&self, confirmed: &RestorePlan) -> Result<Restoration, Error> {
        let name = &confirmed.archive.name;
        let _lock = self.runs.lock(name)?;
        let options = confirmed.options;
        match self.workspaces.plan_restore(self.archives, name, options)? {
            RestorePlanned::Ready(plan)
                if plan.archive.id == confirmed.archive.id
                    && confirmed.stopped.covers_directory(&plan.stopped) =>
            {
                let mut stopped = StoppedRestore::nothing();
                let why = match self.workspaces.restore_after_undo(
                    self.archives,
                    *plan,
                    self.runs,
                    &mut stopped,
                ) {
                    Ok(RestoreOutcome::Restored(done)) => return Ok(Restoration::Done(done)),
                    Ok(RestoreOutcome::Refused(refusal)) => Unrestored::Refused(refusal),
                    Err(error) => Unrestored::Failed(error),
                };
                match (stopped.directory.is_some(), why) {
                    (true, why) => Ok(Restoration::Unrestored {
                        stopped,
                        why: Box::new(why),
                    }),
                    (false, Unrestored::Refused(refusal)) => Ok(Restoration::Refused(refusal)),
                    (false, Unrestored::Failed(error)) => Err(error),
                }
            }
            RestorePlanned::Ready(_) => Ok(Restoration::Changed),
            RestorePlanned::Unchanged { .. } => Ok(Restoration::Unchanged),
            RestorePlanned::Refused(refusal) => Ok(Restoration::Refused(refusal)),
        }
    }
}

/// Reports whether `again`, the plan under the lock, deletes, loses or warns
/// of something that `confirmed` does not hold, which nobody has seen. A warning
/// names only the first files and no value, so what the warnings are made from is
/// compared too.
fn gained(confirmed: &ArchivePlan, again: &ArchivePlan) -> bool {
    let lists = [
        (&confirmed.removal.manifest, &again.removal.manifest),
        (&confirmed.lost, &again.lost),
        (&confirmed.warnings, &again.warnings),
    ];
    let named = lists
        .iter()
        .any(|(seen, now)| now.iter().any(|item| !seen.contains(item)));
    named
        || again.not_restored.iter().any(|(folder, now)| {
            let seen = confirmed.not_restored.get(folder);
            seen.is_none_or(|seen| !seen.gained(now).is_empty())
        })
}

/// Reports whether `volumes` holds a volume that the question did not
/// name, which `named` lists.
fn unnamed(volumes: &Volumes, named: &[String]) -> bool {
    volumes.names().iter().any(|volume| !named.contains(volume))
}
