//! Carries out a planned removal, and deletes a clone or a directory for it,
//! for an undo and for an archive.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::removal::loses_more;
use super::{Fate, Removal, RemovalOutcome, RemovalPlan, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::record::Checkout;

/// The suffix of a checkout's directory while a removal holds it aside.
pub(crate) const ASIDE_SUFFIX: &str = ".mxv-removing";

/// Returns the hidden path beside `checkout` whose name ends in `suffix`,
/// or `None` for a path without a name.
pub(crate) fn beside(checkout: &Path, suffix: &str) -> Option<PathBuf> {
    let name = checkout.file_name()?.to_str()?;
    Some(checkout.with_file_name(format!(".{name}{suffix}")))
}

/// Deletes the clone at `checkout` and everything in it. It first moves
/// the clone in one rename to the path that [`beside`] gives for
/// [`ASIDE_SUFFIX`], so a deletion that stops partway leaves no checkout
/// behind that has lost its `.git`, and the next removal finds the clone
/// gone and deletes what is left aside. It then deletes the moved clone as
/// [`delete_directory`] does. A clone that is already gone is no error.
pub(crate) fn delete_clone(checkout: &Path) -> Result<(), Error> {
    let Some(aside) = beside(checkout, ASIDE_SUFFIX) else {
        return Err(Error::Unwritable {
            path: checkout.to_path_buf(),
            source: io::ErrorKind::InvalidInput.into(),
        });
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "moving a clone aside to delete it writes no durable file, so it does not go through the store module (DUR-1)"
    )]
    let moved = fs::rename(checkout, &aside);
    match moved {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(Error::Unwritable {
                path: checkout.to_path_buf(),
                source,
            });
        }
    }
    delete_directory(&aside)
}

/// Deletes the directory `path` and everything in it by file descriptor,
/// as `mxv clean` deletes a disposable path, so a directory that another
/// process swaps for a symbolic link is never followed and nothing outside
/// `path` is touched. No deadline covers it. A symbolic link at `path` is
/// deleted itself, and a directory that is already gone is no error.
pub(crate) fn delete_directory(path: &Path) -> Result<(), Error> {
    let unwritable = |source| Error::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(unwritable(source)),
    }
    let (Some(parent), Some(name)) = (
        path.parent(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return Err(unwritable(io::ErrorKind::InvalidInput.into()));
    };
    crate::disk::remove_tree(parent, &format!("{name}/"))
        .map_err(|(path, source)| Error::Unwritable { path, source })
}

/// How `delete_planned_inner` handles `<workspace>/mxv.toml`.
enum ManifestDeletion {
    /// Remove any non-directory `mxv.toml` (including symlinks), for `mxv remove`.
    AnyNonDir,
    /// Remove only a regular-file `mxv.toml` that was archived, for `mxv archive`.
    RegularOnly,
    /// Leave `mxv.toml` untouched on disk because it was not archived.
    Skip,
}

impl<B: Backend> Workspaces<B> {
    /// Deletes the disposable directories `paths` of `checkout` by file
    /// descriptor, with no deadline, before git or mxv deletes the rest of
    /// the checkout. Each path must still pass the checks that `mxv clean`
    /// makes after git's report. A path that fails them, such as one that
    /// is gone or now holds a nested repository, is left to the deletion
    /// of the checkout, which deletes or refuses it as before.
    fn delete_disposable(&self, checkout: &Checkout, paths: &[String]) -> Result<(), Error> {
        for path in paths {
            if self.undeletable(checkout, path)?.is_some() {
                continue;
            }
            crate::disk::remove_tree(&checkout.path, path)
                .map_err(|(path, source)| Error::Unwritable { path, source })?;
        }
        Ok(())
    }

    /// Carries out `confirmed`, which [`Workspaces::plan_removal`] returned
    /// and the caller confirmed. It plans the removal again first, because
    /// the workspace may have changed while the caller confirmed, and
    /// returns [`RemovalOutcome::Changed`] without removing anything when
    /// the new plan refuses the removal, or would lose commits that no
    /// branch holds or discard changes that `confirmed` did not show.
    /// Otherwise it removes each checkout, removes the workspace's `AGENTS.md`
    /// and directory, and deletes the record. The workspace's directory stays
    /// when it still holds other files. It returns what it did.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::plan_removal`], the failures of
    /// the backend's removal commands, and [`Error::Unwritable`] when
    /// `AGENTS.md`, the directory or the record cannot be removed. The
    /// steps before the failure stay done, and the record stays, so the
    /// caller can run the removal again.
    ///
    /// Each checkout's [`CheckoutRemoval::disposable`] directories are
    /// deleted first, by file descriptor and with no deadline. A clone is
    /// moved aside before it is deleted, and what an earlier removal left
    /// aside is deleted first, so a removal that stopped partway is finished
    /// by the next one.
    ///
    /// [`CheckoutRemoval::disposable`]: crate::CheckoutRemoval::disposable
    pub fn remove(&self, confirmed: Removal) -> Result<RemovalOutcome, Error> {
        let mut removal = match self.plan_removal(&confirmed.workspace.name, confirmed.allow)? {
            RemovalPlan::Ready(fresh) if !loses_more(&fresh, &confirmed) => fresh,
            plan @ (RemovalPlan::Ready(_)
            | RemovalPlan::NotFound
            | RemovalPlan::Dirty { .. }
            | RemovalPlan::IgnoredFiles { .. }
            | RemovalPlan::Unpushed { .. }
            | RemovalPlan::Stashed { .. }
            | RemovalPlan::Unowned { .. }) => return Ok(RemovalOutcome::Changed(plan)),
        };
        for (planned, seen) in removal.checkouts.iter_mut().zip(&confirmed.checkouts) {
            planned.branch = seen.branch;
        }
        Ok(RemovalOutcome::Done(self.delete_planned(removal)?))
    }

    /// Executes an already-planned removal without running [`Workspaces::plan_removal`]
    /// a second time. Callers must hold the workspace lock and have planned
    /// `removal` under that lock.
    pub(crate) fn delete_planned(&self, removal: Removal) -> Result<Removal, Error> {
        self.delete_planned_inner(removal, ManifestDeletion::AnyNonDir)
    }

    /// Executes an already-planned removal after `mxv archive` has written
    /// `archive.json`. Only removes a regular-file `mxv.toml` when
    /// `archived_manifest` is `true`; leaves unarchived or non-regular
    /// `mxv.toml` entries untouched on disk.
    pub(crate) fn delete_archived_workspace(
        &self,
        removal: Removal,
        archived_manifest: bool,
    ) -> Result<Removal, Error> {
        let mode = if archived_manifest {
            ManifestDeletion::RegularOnly
        } else {
            ManifestDeletion::Skip
        };
        self.delete_planned_inner(removal, mode)
    }

    fn delete_planned_inner(
        &self,
        mut removal: Removal,
        manifest_deletion: ManifestDeletion,
    ) -> Result<Removal, Error> {
        for planned in &removal.checkouts {
            let checkout = &planned.checkout;
            // What an interrupted deletion of a clone left aside goes first.
            if let Some(aside) = beside(&checkout.path, ASIDE_SUFFIX) {
                delete_directory(&aside)?;
            }
            if planned.directory == Fate::Removed {
                self.delete_disposable(checkout, &planned.disposable)?;
                // The clone holds its branch, so deleting the clone deletes
                // the branch, and nothing of the person's repository changes.
                delete_clone(&checkout.path)?;
            }
        }
        (self.checkpoint)("delete")?;
        let manifest = removal.workspace.manifest_file();
        if matches!(manifest_deletion, ManifestDeletion::Skip) {
            removal.workspace_manifest = None;
        } else {
            match fs::symlink_metadata(&manifest) {
                Ok(metadata)
                    if match manifest_deletion {
                        ManifestDeletion::AnyNonDir => !metadata.file_type().is_dir(),
                        ManifestDeletion::RegularOnly => metadata.file_type().is_file(),
                        ManifestDeletion::Skip => false,
                    } =>
                {
                    match fs::remove_file(&manifest) {
                        Ok(()) => removal.workspace_manifest = Some(manifest),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            removal.workspace_manifest = None;
                        }
                        Err(source) => {
                            return Err(Error::Unwritable {
                                path: manifest,
                                source,
                            });
                        }
                    }
                }
                Ok(_) => {
                    removal.workspace_manifest = None;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    removal.workspace_manifest = None;
                }
                Err(source) => {
                    return Err(Error::Unwritable {
                        path: manifest,
                        source,
                    });
                }
            }
        }
        let agents = removal.workspace.agents_file();
        match fs::remove_file(&agents) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Unwritable {
                    path: agents,
                    source,
                });
            }
        }
        crate::marker::delete(&removal.workspace.path)?;
        removal.directory = match fs::remove_dir(&removal.workspace.path) {
            Ok(()) => Fate::Removed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Fate::Missing,
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Fate::Kept,
            Err(source) => {
                return Err(Error::Unwritable {
                    path: removal.workspace.path.clone(),
                    source,
                });
            }
        };
        self.store.delete(&removal.workspace.name)?;
        Ok(removal)
    }
}
