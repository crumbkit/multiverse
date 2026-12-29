//! Planning a restore of an archived workspace and carrying it out.

use crate::archive::{Archive, ArchiveState, ArchivedOrigin, Archives, RestoreMark, root};
use crate::backend::Backend;
use crate::error::Error;
use crate::health::{self, Rebuilt};
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::runs::Runs;
use crate::workspaces::{MadeSoFar, Workspaces};
use lost::lost_items;
use mirror::missing_commit;

mod delete;
mod kept_refs;
mod lost;
mod mirror;
mod outcome;
mod rebuild;
mod refusal;
mod stopped;

pub use outcome::{
    ArchivedRemoval, PortChange, PutBack, RestoreOptions, RestoreOutcome, RestorePlan,
    RestorePlanned, Restored,
};
pub use refusal::{LostPin, MirrorLoss, RestoreRefusal};
use stopped::refuse_other_files;
pub use stopped::{OtherFiles, StoppedBranch, StoppedRestore, Unrestored, path_is_free};

impl<B: Backend> Workspaces<B> {
    /// Returns whether the archive `name` can be restored, and changes
    /// nothing. With `options.force`, the restore leaves out an ignored
    /// entry whose tar entry is damaged instead of refusing. It reads only
    /// local state: a clone whose mirror is gone refuses with
    /// [`RestoreRefusal::MirrorMissing`] unless `options.from_origin`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] when the archive
    /// holds the mark of a restore that stopped after it made the
    /// workspace's directory, and the directory holds an entry that the
    /// mark does not account for. A symbolic link at its path refuses with
    /// [`RestoreRefusal::NameTaken`]. Returns the errors of [`Archives::read`],
    /// and of the backend's lookups.
    pub fn plan_restore(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: RestoreOptions,
    ) -> Result<RestorePlanned, Error> {
        self.same_host(archives)?;
        let refused = |refusal| Ok(RestorePlanned::Refused(refusal));
        let workspace = self.store.read(name)?;
        let Some(archive) = archives.read(name)? else {
            if workspace.is_some() {
                return Ok(RestorePlanned::Unchanged { stale: None });
            }
            return refused(RestoreRefusal::NotFound);
        };
        if archive.state != ArchiveState::Archived {
            return refused(RestoreRefusal::Unfinished(Box::new(archive)));
        }
        // A move to a dated name that stopped split the archive's files
        // between two records, which a repair finishes. A restore of one
        // would delete the pins of both.
        let own = |workspace| health::rebuilt(&archive, workspace) == Rebuilt::Whole;
        if workspace.as_ref().is_none_or(own) && archives.other_half(&archive)?.is_some() {
            return refused(RestoreRefusal::Unfinished(Box::new(archive)));
        }
        // A workspace of the archive's id whose directories are partly
        // gone refuses below, because the archive may hold the only copies
        // of its files.
        if let Some(workspace) = &workspace
            && health::rebuilt(&archive, workspace) == Rebuilt::Whole
        {
            return Ok(RestorePlanned::Unchanged {
                stale: Some(Box::new(archive)),
            });
        }
        let record = workspace.is_some();
        if record || !path_is_free(&archive)? {
            return refused(RestoreRefusal::NameTaken {
                path: archive.path,
                record,
            });
        }
        if !archive.host_files.is_empty() && archives.hook().is_none() {
            return refused(RestoreRefusal::HostHookMissing {
                owner: archive.owner().cloned(),
            });
        }
        refuse_other_files(&archive, &self.host)?;
        if let Some(path) = root::first_changed(archives, &archive)? {
            return refused(RestoreRefusal::RootFileChanged { path });
        }
        let mut missing_mirrors = Vec::new();
        let mut gone = Vec::new();
        for checkout in &archive.checkouts {
            if let Some(mirror) = &checkout.mirror {
                // Only a clone connects to its origin, and an origin that an
                // older archive recorded with a query is refused before the
                // restore makes anything.
                if let Some(Err(refusal)) = checkout.origin.as_ref().map(ArchivedOrigin::url) {
                    return refused(RestoreRefusal::OriginRefused {
                        folder: checkout.folder.clone(),
                        refusal,
                    });
                }
                let exists = mirror.join("HEAD").is_file();
                let lost = !exists || self.pins_gone(checkout)?;
                if lost && checkout.origin.is_none() {
                    return refused(missing_commit(checkout));
                }
                if lost {
                    if options.from_origin {
                        missing_mirrors.push(checkout.folder.clone());
                    } else {
                        gone.push(MirrorLoss {
                            folder: checkout.folder.clone(),
                            mirror: mirror.clone(),
                            items: lost_items(checkout),
                        });
                    }
                    continue;
                }
                if let Some(refusal) = self.missing(checkout)? {
                    return refused(refusal);
                }
                continue;
            }
            if !checkout.source.is_dir() {
                return Err(Error::RepositoryNotFound {
                    path: checkout.source.clone(),
                });
            }
            if let Some(refusal) = self.missing(checkout)? {
                return refused(refusal);
            }
            if checkout.detached {
                continue;
            }
            let tip = self
                .backend
                .branch_tip(&checkout.source, &checkout.branch)?;
            if let Some(tip) = tip
                && tip != checkout.commit
            {
                return refused(RestoreRefusal::BranchMoved {
                    folder: checkout.folder.clone(),
                    branch: checkout.branch.clone(),
                    pinned: checkout.commit.clone(),
                    tip,
                });
            }
        }
        if !gone.is_empty() {
            return refused(RestoreRefusal::MirrorMissing { checkouts: gone });
        }
        let stopped = self.stopped_restore(&archive)?;
        Ok(RestorePlanned::Ready(Box::new(RestorePlan {
            stopped,
            archive,
            missing_mirrors,
            options,
        })))
    }

    /// Rebuilds the workspace of `confirmed`, which
    /// [`Workspaces::plan_restore`] returned and the caller confirmed, and
    /// deletes the archive. It checks the plan again first, and deletes of
    /// an earlier restore that stopped only the directory and the branches
    /// that `confirmed` names. A failure deletes what the run made and keeps
    /// the archive.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of the backend's commands and of the writes.
    pub fn restore(
        &self,
        archives: &Archives,
        confirmed: RestorePlan,
        runs: &Runs,
    ) -> Result<RestoreOutcome, Error> {
        self.restore_after_undo(archives, confirmed, runs, &mut StoppedRestore::nothing())
    }

    /// Restores as [`Workspaces::restore`] does, and writes what it deleted
    /// of an earlier restore that stopped to `undone`, which holds it
    /// when the restore then refuses or fails too.
    pub(crate) fn restore_after_undo(
        &self,
        archives: &Archives,
        confirmed: RestorePlan,
        runs: &Runs,
        undone: &mut StoppedRestore,
    ) -> Result<RestoreOutcome, Error> {
        self.same_host(archives)?;
        let name = confirmed.archive.name.clone();
        let plan = match self.plan_restore(archives, &name, confirmed.options)? {
            RestorePlanned::Ready(plan) => *plan,
            RestorePlanned::Refused(refusal) => return Ok(RestoreOutcome::Refused(refusal)),
            // Another command restored the workspace after the plan.
            RestorePlanned::Unchanged { .. } => {
                return Ok(RestoreOutcome::Refused(RestoreRefusal::NameTaken {
                    path: confirmed.archive.path,
                    record: true,
                }));
            }
        };
        let mut original = plan.archive;
        // A restore that died left a mark of what it made. It is undone
        // here, under the lock that the caller holds, before this run makes
        // anything.
        self.undo_stopped_restore(archives, &mut original, &confirmed.stopped, undone)?;
        let mut archive = original.clone();
        let mut warnings = Vec::new();
        let mut lost_pins = Vec::new();
        let mut fresh = Vec::new();
        if plan.options.from_origin {
            for (checkout, kept) in archive.checkouts.iter_mut().zip(&original.checkouts) {
                let Some(mirror) = kept.mirror.as_deref() else {
                    continue;
                };
                if self.ensure_mirror(kept, mirror, &mut warnings)? {
                    if let Some(refusal) = self.salvage(checkout, &mut lost_pins)? {
                        return Ok(RestoreOutcome::Refused(refusal));
                    }
                    fresh.push(kept.folder.clone());
                } else if let Some(refusal) = self.missing(kept)? {
                    return Ok(RestoreOutcome::Refused(refusal));
                }
            }
        }
        (self.checkpoint)("mirrors")?;
        // The record is written last, once every checkout is in place, so
        // it is written live.
        let mut workspace = archive.workspace().finished().with_host(&self.host);
        let mut made = MadeSoFar {
            record_not_ours: true,
            ..MadeSoFar::default()
        };
        let mut put_back = Vec::new();
        let mut lost = Vec::new();
        let built = self.rebuild(
            archives,
            &archive,
            plan.options.force,
            &mut workspace,
            &mut made,
            &mut put_back,
            &mut lost,
            runs,
        );
        let ports = match built {
            Ok(Ok(ports)) => ports,
            Ok(Err(refusal)) => {
                self.undo_failed(archives, &archive, &workspace, made);
                return Ok(RestoreOutcome::Refused(refusal));
            }
            Err(error) => {
                self.undo_failed(archives, &archive, &workspace, made);
                return Err(error);
            }
        };
        // The workspace's record exists now, so the mark must go before
        // anything can remove the workspace and leave the mark to name a
        // directory that something else may hold by then.
        self.mark(archives, &archive.name, None)?;
        (self.checkpoint)("record")?;
        if archive.containers_ran {
            runs.remember_containers(&archive.name)?;
        }
        // A mirror made again holds none of the archive's pins.
        let mut pinned = original;
        pinned
            .checkouts
            .retain(|checkout| !fresh.contains(&checkout.folder));
        warnings.extend(self.delete_pins(&pinned));
        if let Err(error) = archives.delete(&archive) {
            warnings.push(format!(
                "mxv rebuilt the workspace and could not delete its archive; `mxv remove --archived {}` deletes it: {error}",
                archive.name
            ));
        }
        Ok(RestoreOutcome::Restored(Box::new(Restored {
            workspace,
            ports,
            put_back,
            lost,
            lost_pins,
            warnings,
            stopped: undone.clone(),
        })))
    }

    /// Deletes what a failed restore made, and clears the mark when every
    /// step succeeded. A reference that another workspace or archive can
    /// count on stays, as [`Workspaces::refs_to_delete`] says. When mxv
    /// cannot tell, every reference stays, and so does the mark, so the next
    /// restore or repair decides again.
    fn undo_failed(
        &self,
        archives: &Archives,
        archive: &Archive,
        workspace: &Workspace,
        mut made: MadeSoFar,
    ) {
        let refs = self.refs_to_delete(archives, archive, &made);
        let decided = refs.is_ok();
        made.refs = refs.unwrap_or_default();
        if self.unmake(archive, workspace, &made) && decided {
            self.clear_mark(archives, &archive.name);
        }
    }

    /// Deletes what a failed restore made, as `made` records it, and the
    /// root files that it wrote back.
    /// Returns whether every step succeeded.
    fn unmake(&self, archive: &Archive, workspace: &Workspace, made: &MadeSoFar) -> bool {
        if made.directory {
            let _ = root::delete_entries(&archive.root, &archive.path);
        }
        self.undo(workspace, made)
    }

    /// Writes the record of `name` without its mark after a failed restore
    /// deleted what the run made. The caller reports the failure that
    /// stopped the run, so a write that fails leaves the mark, which the
    /// next restore or a repair undoes again.
    fn clear_mark(&self, archives: &Archives, name: &WorkspaceName) {
        let _ = self.mark(archives, name, None);
    }

    /// Writes the record of `name` with `made` as its mark, or without a
    /// mark, before the run makes what `made` lists. It changes only the
    /// mark of the record that is on disk, so what a restore from an origin
    /// trims from its own copy of the archive is never written.
    fn mark(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        made: Option<&MadeSoFar>,
    ) -> Result<(), Error> {
        let Some(mut record) = archives.read(name)? else {
            return Ok(());
        };
        record.restoring = made.map(|made| RestoreMark(made.clone()));
        archives.write(&mut record)
    }
}
