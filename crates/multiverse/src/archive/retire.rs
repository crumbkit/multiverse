//! Carrying out an archive in a single fail-safe order: commit uncommitted
//! work via a temporary index, pin every ref into each mirror and verify each
//! pin resolves, copy workspace `mxv.toml`, write `archive.json` atomically,
//! and only then delete the checkouts, workspace directory (when empty), and
//! workspace record.

use std::path::Path;

use crate::archive::admit::{ArchivePlan, ArchivePlanned, ArchiveRefusal};
use crate::archive::record::manifest;
use crate::archive::{Archive, ArchivedCheckout, Archives, KeptWip};
use crate::backend::Backend;
use crate::disk::DisposablePath;
use crate::error::Error;
use crate::printable::in_quotes;
use crate::workspaces::{BranchFate, CheckoutRemoval, Fate, Mode, Removal, Workspaces};

mod checkout;

/// The outcome of [`Workspaces::archive`].
#[derive(Debug)]
pub enum ArchiveOutcome {
    /// The pins and `archive.json` are durable and the workspace is deleted.
    Retired {
        /// The durable `Archived` record.
        archive: Box<Archive>,
        /// What the removal of the workspace did.
        removal: Box<Removal>,
        /// Each disposable directory that the archive deleted, with its
        /// size measured before deletion.
        disposable: Vec<DisposablePath>,
        /// Unused (retained as empty for schema compatibility).
        late: Vec<String>,
    },
    /// The archive stopped before deleting anything.
    Refused(ArchiveRefusal),
}

/// Returns each checkout that `plan` retires, with its entry in `archive`,
/// whose checkouts are in the plan's order.
fn retiring_in<'a>(
    plan: &'a ArchivePlan,
    archive: &'a Archive,
) -> impl Iterator<Item = (&'a CheckoutRemoval, &'a ArchivedCheckout)> {
    plan.removal
        .checkouts
        .iter()
        .zip(&archive.checkouts)
        .filter(|(planned, _)| planned.directory == Fate::Removed)
}

impl<B: Backend> Workspaces<B> {
    /// Carries out `confirmed`, which [`Workspaces::plan_archive`] returned
    /// and the caller confirmed. The caller holds the workspace's lock and
    /// has stopped its processes.
    ///
    /// Failsafe invariant: nothing in the live workspace is deleted until
    /// every checkout's WIP commit (if dirty) and mirror pins are verified
    /// and `archive.json` is durably written.
    ///
    /// # Errors
    ///
    /// Returns the failures of the backend's commands and of the writes.
    pub fn archive(
        &self,
        archives: &Archives,
        confirmed: ArchivePlan,
    ) -> Result<ArchiveOutcome, Error> {
        let name = confirmed.removal.workspace.name.clone();
        // Re-plan under the lock after processes have stopped so we capture
        // the exact current state.
        let mut plan = match self.admit(
            archives,
            &name,
            confirmed.options,
            Mode::Change,
            Some(confirmed.id.clone()),
            false,
        )? {
            ArchivePlanned::Ready(plan) => *plan,
            ArchivePlanned::Refused(refusal) => return Ok(ArchiveOutcome::Refused(refusal)),
            ArchivePlanned::Unchanged(_) => {
                return Ok(ArchiveOutcome::Refused(ArchiveRefusal::NotFound));
            }
        };
        if let Some(new) = plan.lost.iter().find(|item| !confirmed.lost.contains(item)) {
            return Ok(ArchiveOutcome::Refused(ArchiveRefusal::SourceChanged {
                folder: name.to_string(),
                differences: vec![format!(
                    "--force would lose more than mxv showed: {}",
                    in_quotes(new)
                )],
            }));
        }
        // If resuming a crash that happened during workspace deletion after
        // `archive.json` was already written, skip pinning and finish removal.
        if let Some(existing) = plan.resuming.take() {
            return self.finish_removal(existing, plan.removal, plan.disposable);
        }
        let index = archives.wip_index(&name)?;
        // Ensure a legacy workspace without a stable id gets one before
        // `archive.json` is written.
        let workspace = &mut plan.removal.workspace;
        if workspace.id.is_none() {
            self.store.ensure_id(workspace)?;
        }
        let mut archive = plan.record(&name);
        let persist = (|| -> Result<(), Error> {
            self.commit_wip(&plan, &mut archive, &index)?;
            (self.checkpoint)("wip")?;
            for (planned, archived) in retiring_in(&plan, &archive) {
                self.pin(planned, archived)?;
            }
            (self.checkpoint)("pins")?;
            for (_, archived) in retiring_in(&plan, &archive) {
                self.verify_pins(archived)?;
            }
            manifest::copy_in(archives, &mut archive, &plan.removal.workspace)?;
            (self.checkpoint)("root")?;
            archives.write(&archive)?;
            Ok(())
        })();
        if let Err(error) = persist {
            // Best-effort cleanup of pins and uncommitted staging files written
            // before `archive.json` became durable so failed runs leave no
            // orphan mirror pins or unrecorded archive directories.
            let _ = self.delete_pins(&archive);
            let dir = archives.dir_of(&name);
            if !dir.join("archive.json").exists() {
                let _ = std::fs::remove_file(&index);
                let _ = std::fs::remove_file(dir.join(crate::archive::MANIFEST_COPY));
                let _ = std::fs::remove_dir(&dir);
            }
            return Err(error);
        }
        (self.checkpoint)("archived")?;
        self.finish_removal(archive, plan.removal, plan.disposable)
    }

    /// Writes the commits of the uncommitted work of each checkout that
    /// `plan` retires and that has any, and names them in `archive`. The
    /// commits take the archive's time, so a later run writes the same
    /// commits for the same work.
    fn commit_wip(
        &self,
        plan: &ArchivePlan,
        archive: &mut Archive,
        index: &Path,
    ) -> Result<(), Error> {
        let time = archive.time;
        for (planned, archived) in plan.removal.checkouts.iter().zip(&mut archive.checkouts) {
            if planned.directory != Fate::Removed {
                continue;
            }
            let has_work = plan
                .uncommitted
                .iter()
                .any(|work| work.folder == planned.checkout.name && !work.changes.is_empty());
            archived.kept.wip = if has_work {
                let written = self.backend.write_wip(
                    &planned.checkout.path,
                    index,
                    plan.left_out(&planned.checkout.name),
                    time,
                )?;
                Some(KeptWip {
                    index: written.index,
                    worktree: written.worktree,
                })
            } else {
                None
            };
        }
        Ok(())
    }

    /// Deletes the workspace's checkouts, managed files, empty workspace
    /// directory (preserving extra root files), and live workspace record
    /// after `archive` is durable on disk.
    fn finish_removal(
        &self,
        archive: Archive,
        mut removal: Removal,
        disposable: Vec<DisposablePath>,
    ) -> Result<ArchiveOutcome, Error> {
        for planned in &mut removal.checkouts {
            planned.branch = BranchFate::KeptUnmerged { commits: None };
            planned.tip = None;
        }
        let removal = self.delete_archived_workspace(removal, archive.manifest.is_some())?;
        (self.checkpoint)("removed")?;
        Ok(ArchiveOutcome::Retired {
            archive: Box::new(archive),
            removal: Box::new(removal),
            disposable,
            late: Vec::new(),
        })
    }
}
