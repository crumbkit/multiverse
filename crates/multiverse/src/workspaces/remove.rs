//! Carries out a planned removal, and deletes a clone or a directory for it,
//! for an undo and for an archive.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::removal::loses_more;
use super::{BranchFate, Fate, Removal, RemovalKind, RemovalOutcome, RemovalPlan, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::record::{Checkout, WorkspaceKind};

/// The suffix of a checkout's directory while a removal holds it aside.
pub(crate) const ASIDE_SUFFIX: &str = ".mxv-removing";

/// The suffix of a checkout's directory while an archive holds it in
/// quarantine.
pub(crate) const QUARANTINE_SUFFIX: &str = ".mxv-archiving";

/// Returns the hidden path beside `checkout` whose name ends in `suffix`,
/// or `None` for a path without a name.
///
/// Under [`QUARANTINE_SUFFIX`], `.app.mxv-archiving` beside `app`, an
/// archive holds a checkout while it compares it with what it admitted, so
/// what stands there is whole. A checkout that passes moves on to the name
/// under [`ASIDE_SUFFIX`], `.app.mxv-removing`, from which [`delete_clone`]
/// and an archive delete it.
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
    /// Otherwise it removes each checkout, deletes each branch that the
    /// plan deletes while the branch still points at the commit that the
    /// plan saw, removes the workspace's `AGENTS.md` and directory, and
    /// deletes the record. A branch that moved since the plan stays, as
    /// [`BranchFate::KeptMoved`]. The workspace's directory stays when it
    /// still holds other files. It returns what it did.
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
    /// deleted first, by file descriptor and with no deadline, so a large
    /// `target/` never runs into the deadline of `git worktree remove`. A
    /// clone is moved aside before it is deleted, and what an earlier
    /// removal left aside is deleted first, so a removal that stopped
    /// partway is finished by the next one. A worktree whose `.git` file is
    /// gone, as [`CheckoutRemoval::partial_worktree`] reports, is deleted by
    /// file descriptor and then pruned from its repository.
    ///
    /// [`CheckoutRemoval::disposable`]: crate::CheckoutRemoval::disposable
    /// [`CheckoutRemoval::partial_worktree`]: crate::CheckoutRemoval::partial_worktree
    pub fn remove(&self, confirmed: Removal) -> Result<RemovalOutcome, Error> {
        let mut removal = match self.plan_removal(&confirmed.workspace.name, confirmed.allow)? {
            RemovalPlan::Ready(fresh) if !loses_more(&fresh, &confirmed) => fresh,
            plan @ (RemovalPlan::Ready(_)
            | RemovalPlan::NotFound
            | RemovalPlan::Dirty { .. }
            | RemovalPlan::IgnoredFiles { .. }
            | RemovalPlan::StrayCommits { .. }
            | RemovalPlan::Unpushed { .. }
            | RemovalPlan::Stashed { .. }
            | RemovalPlan::Locked { .. }
            | RemovalPlan::Unowned { .. }) => return Ok(RemovalOutcome::Changed(plan)),
        };
        for (planned, seen) in removal.checkouts.iter_mut().zip(&confirmed.checkouts) {
            let checkout = &planned.checkout;
            // What an interrupted deletion of a clone left aside goes first.
            if let Some(aside) = beside(&checkout.path, ASIDE_SUFFIX) {
                delete_directory(&aside)?;
            }
            if planned.directory == Fate::Removed && !planned.partial_worktree() {
                self.delete_disposable(checkout, &planned.disposable)?;
            }
            if removal.workspace.kind == WorkspaceKind::Clone {
                // The clone holds its branch, so deleting the clone deletes
                // the branch, and nothing of the person's repository changes.
                if planned.directory == Fate::Removed {
                    delete_clone(&checkout.path)?;
                }
                planned.branch = seen.branch;
                continue;
            }
            if matches!(planned.kind, RemovalKind::Worktree { unlock: true, .. }) {
                self.backend
                    .unlock_checkout(&checkout.source, &checkout.path)?;
            }
            match planned.directory {
                Fate::Removed if planned.partial_worktree() => {
                    delete_directory(&checkout.path)?;
                    if checkout.source.is_dir() {
                        self.backend.prune_checkouts(&checkout.source)?;
                    }
                }
                Fate::Removed => {
                    self.backend.remove_checkout(
                        &checkout.source,
                        &checkout.path,
                        removal.allow.discard_changes,
                    )?;
                }
                Fate::Missing | Fate::Kept => {
                    if checkout.source.is_dir() {
                        self.backend.prune_checkouts(&checkout.source)?;
                    }
                }
            }
            // The branch's fate is the one that the caller confirmed, at
            // the commit that the caller saw.
            planned.branch = seen.branch;
            planned.tip.clone_from(&seen.tip);
            let deletes = matches!(
                planned.branch,
                BranchFate::Deleted | BranchFate::DeletedUnmerged { .. }
            );
            let Some(tip) = planned.tip.as_deref().filter(|_| deletes) else {
                continue;
            };
            if let Err(error) =
                self.backend
                    .delete_branch_at(&checkout.source, &checkout.branch, tip)
            {
                planned.branch = match self
                    .backend
                    .branch_tip(&checkout.source, &checkout.branch)?
                {
                    None => BranchFate::Missing,
                    Some(now) if now != tip => BranchFate::KeptMoved,
                    Some(_) => return Err(error),
                };
            }
        }
        let manifest = removal.workspace.manifest_file();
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
        Ok(RemovalOutcome::Done(removal))
    }
}
