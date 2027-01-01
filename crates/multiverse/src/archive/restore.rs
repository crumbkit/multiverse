//! Planning a restore of an archived workspace and carrying it out.

use crate::archive::{Archive, ArchiveState, ArchivedOrigin, Archives};
use crate::backend::Backend;
use crate::error::Error;
use crate::health::{Rebuilt, rebuilt};
use crate::name::WorkspaceName;
use crate::runs::Runs;
use crate::workspaces::{Entry, MadeSoFar, Workspaces};
use lost::lost_items;
use mirror::missing_commit;

mod delete;
mod lost;
mod mirror;
mod outcome;
mod rebuild;
mod refusal;

pub use outcome::{
    ArchivedRemoval, PortChange, PutBack, RestoreOptions, RestoreOutcome, RestorePlan,
    RestorePlanned, Restored,
};
pub use refusal::{LostPin, MirrorLoss, RestoreRefusal};

/// Reports whether the path of `archive` is free for a restore (nothing exists
/// at that path, including symlinks).
///
/// # Errors
///
/// Returns [`Error::Inaccessible`] when the path's metadata cannot be read.
pub fn path_is_free(archive: &Archive) -> Result<bool, Error> {
    Ok(Entry::at(&archive.path)? == Entry::Absent)
}

impl<B: Backend> Workspaces<B> {
    /// Returns whether the archive `name` can be restored, and changes
    /// nothing. Without `options.force`, a legacy archive that still holds
    /// `root/` or `$XDG_DATA_HOME/mxv/archives/<id>` files on disk refuses
    /// with [`RestoreRefusal::LegacyFiles`] so those files are not silently
    /// discarded. It reads only local state: a clone whose mirror is gone
    /// refuses with [`RestoreRefusal::MirrorMissing`] unless
    /// `options.from_origin`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Archives::read`], path checks, and the
    /// backend's lookups.
    pub fn plan_restore(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: RestoreOptions,
    ) -> Result<RestorePlanned, Error> {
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
        // If an earlier restore already rebuilt the whole workspace and wrote
        // its live record before crashing prior to deleting the archive,
        // report unchanged with `stale` so the caller deletes the archive.
        if let Some(workspace) = &workspace
            && rebuilt(&archive, workspace) == Rebuilt::Whole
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
        if !options.force {
            let paths = archives.legacy_files(&archive)?;
            if !paths.is_empty() {
                return refused(RestoreRefusal::LegacyFiles { paths });
            }
        }
        let mut missing_mirrors = Vec::new();
        let mut gone = Vec::new();
        for checkout in &archive.checkouts {
            let mirror = &checkout.mirror;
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
        }
        if !gone.is_empty() {
            return refused(RestoreRefusal::MirrorMissing { checkouts: gone });
        }
        Ok(RestorePlanned::Ready(Box::new(RestorePlan {
            archive,
            missing_mirrors,
            options,
        })))
    }

    /// Rebuilds the workspace of `confirmed`, which
    /// [`Workspaces::plan_restore`] returned and the caller confirmed, writes
    /// the live workspace record, and only then deletes the mirror pins and
    /// archive. A failure deletes what this run made and keeps the archive
    /// intact.
    ///
    /// # Errors
    ///
    /// Returns the errors of the backend's commands and of the writes.
    pub fn restore(
        &self,
        archives: &Archives,
        confirmed: RestorePlan,
        runs: &Runs,
    ) -> Result<RestoreOutcome, Error> {
        let name = confirmed.archive.name.clone();
        let plan = match self.plan_restore(archives, &name, confirmed.options)? {
            RestorePlanned::Ready(plan) => *plan,
            RestorePlanned::Refused(refusal) => return Ok(RestoreOutcome::Refused(refusal)),
            RestorePlanned::Unchanged { .. } => {
                return Ok(RestoreOutcome::Refused(RestoreRefusal::NameTaken {
                    path: confirmed.archive.path,
                    record: true,
                }));
            }
        };
        let original = plan.archive;
        let mut archive = original.clone();
        let mut warnings = Vec::new();
        let mut lost_pins = Vec::new();
        let mut fresh = Vec::new();
        if plan.options.from_origin {
            for (checkout, kept) in archive.checkouts.iter_mut().zip(&original.checkouts) {
                let mirror = kept.mirror.as_path();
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
        // The live record is written last, once every checkout is in place.
        let mut workspace = archive.workspace().finished();
        let mut made = MadeSoFar {
            record_not_ours: true,
            ..MadeSoFar::default()
        };
        let mut put_back = Vec::new();
        let built = self.rebuild(
            archives,
            &archive,
            &mut workspace,
            &mut made,
            &mut put_back,
            runs,
        );
        let ports = match built {
            Ok(Ok(ports)) => ports,
            Ok(Err(refusal)) => {
                self.undo(&workspace, &made);
                return Ok(RestoreOutcome::Refused(refusal));
            }
            Err(error) => {
                self.undo(&workspace, &made);
                return Err(error);
            }
        };
        (self.checkpoint)("record")?;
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
            lost: Vec::new(),
            lost_pins,
            warnings,
        })))
    }
}
