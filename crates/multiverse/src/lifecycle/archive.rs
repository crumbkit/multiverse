//! Archiving and restoring a workspace under the lock of its name.

use super::{Archived, Finish, FinishDone, Lifecycle, Restoration, RetireDone, VolumesAsked};
use crate::archive::{
    ArchiveOptions, ArchiveOutcome, ArchivePlan, ArchivePlanned, RestoreOutcome, RestorePlan,
    RestorePlanned,
};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::runs::{DownOutcome, DownResult, Needed};
use crate::workspaces::Mode;
#[cfg(doc)]
use crate::workspaces::Workspaces;

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Plans the archive of the workspace `name` under its lock, then drops
    /// the lock before returning so no lock is held while the person answers
    /// the question.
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

    /// Archives the workspace that `confirmed` planned under the workspace's
    /// lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of the plan, the archive and the run
    /// files.
    pub fn archive(
        &self,
        mut confirmed: ArchivePlan,
        asked: &VolumesAsked,
    ) -> Result<Archived, Error> {
        let name = confirmed.removal.workspace.name.clone();
        let lock = self.runs.lock(&name)?;
        let plan = match self.workspaces.plan_archive(
            self.archives,
            &name,
            confirmed.options,
            Mode::Change,
        )? {
            ArchivePlanned::Ready(plan) => *plan,
            ArchivePlanned::Unchanged(archive) => return Ok(Archived::Unchanged(archive)),
            ArchivePlanned::Refused(refusal) => return Ok(Archived::Refused(refusal)),
        };
        if asked.planned_only && gained(&confirmed, &plan) {
            return Ok(Archived::Changed);
        }
        confirmed.not_restored = plan.not_restored;
        let workspace = plan.removal.workspace;
        if workspace.id != confirmed.removal.workspace.id {
            return Ok(Archived::Changed);
        }
        if let Some(changed) = self.changed_since_merged(&workspace, asked, &[])? {
            return Ok(changed);
        }
        let running = self.runs.running(&workspace)?;
        if running.iter().any(|unit| !asked.units.contains(unit)) {
            return Ok(Archived::Changed);
        }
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
        if let Some(changed) = self.changed_since_merged(&workspace, asked, &running)? {
            return Ok(changed);
        }
        let (archive, removal, disposable, late) =
            match self.workspaces.archive(self.archives, confirmed)? {
                ArchiveOutcome::Retired {
                    archive,
                    removal,
                    disposable,
                    late,
                } => (*archive, *removal, disposable, late),
                ArchiveOutcome::Refused(refusal) => return Ok(Archived::Refused(refusal)),
            };
        let held = self
            .runs
            .forget(&archive.name, archive.workspace_id.as_ref())?;
        (self.workspaces.checkpoint)("forgotten")?;
        Ok(Archived::Done(Box::new(RetireDone {
            removal,
            disposable,
            late,
            finished: FinishDone {
                archive,
                finish: Finish { held },
            },
        })))
    }

    /// Restores the archive that `confirmed` planned under the workspace's
    /// lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for the
    /// whole lock wait, and the errors of the plan and of
    /// [`Workspaces::restore`]. A failure deletes what the run made and
    /// keeps the archive.
    pub fn restore(&self, confirmed: &RestorePlan) -> Result<Restoration, Error> {
        let name = &confirmed.archive.name;
        let _lock = self.runs.lock(name)?;
        let options = confirmed.options;
        match self.workspaces.plan_restore(self.archives, name, options)? {
            RestorePlanned::Ready(plan) if plan.archive.id == confirmed.archive.id => {
                match self.workspaces.restore(self.archives, *plan, self.runs)? {
                    RestoreOutcome::Restored(done) => Ok(Restoration::Done(done)),
                    RestoreOutcome::Refused(refusal) => Ok(Restoration::Refused(refusal)),
                }
            }
            RestorePlanned::Ready(_) => Ok(Restoration::Changed),
            RestorePlanned::Unchanged { .. } => Ok(Restoration::Unchanged),
            RestorePlanned::Refused(refusal) => Ok(Restoration::Refused(refusal)),
        }
    }
}

/// Reports whether `again`, the plan under the lock, deletes, loses or warns
/// of something that `confirmed` does not hold, which nobody has seen.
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
