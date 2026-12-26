//! Deletes what a creation that failed had made, and nothing else.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Workspaces;
use super::remove::{delete_clone, delete_directory};
use crate::archive::KeptRef;
use crate::backend::{Backend, INITIALIZING, RefHolder};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::{Checkout, Workspace};

/// What a run of [`Workspaces::make`] created, so that
/// [`Workspaces::undo`] deletes that and nothing else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MadeSoFar {
    /// Whether the run created the workspace's directory.
    pub(crate) directory: bool,
    /// One entry for each worktree that the run started, in the record's
    /// order: the commit at which the run created its branch, or `None`
    /// when the branch already existed and stays. A checkout whose
    /// `worktree add` then failed counts, because git may have left its
    /// directory.
    pub(crate) branches: Vec<Option<String>>,
    /// Whether the run wrote `AGENTS.md`.
    pub(crate) agents: bool,
    /// Whether the run wrote the marker `.deadband-workspace`.
    pub(crate) marker: bool,
    /// Whether a restore started to put back the host's files, in the
    /// directory that [`Host::host_dir`] names. A mark without it leaves
    /// the key out, so an older mxv reads it.
    ///
    /// [`Host::host_dir`]: crate::Host::host_dir
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) host: bool,
    /// Whether the run wrote the workspace manifest.
    pub(crate) manifest: bool,
    /// The number of checkouts, in the record's order, whose clone the run
    /// started, which may have left a directory behind.
    pub(crate) clones: usize,
    /// Each reference that the run created in a repository that outlives
    /// the workspace, such as a worktree's source, with that repository.
    /// A reference inside a clone goes with the clone.
    pub(crate) refs: Vec<(PathBuf, KeptRef)>,
    /// Whether the record belongs to someone else, because the run did not
    /// write it. A restore writes the record last, so [`Workspaces::undo`]
    /// leaves whatever record has the name alone.
    #[serde(skip)]
    pub(crate) record_not_ours: bool,
}

impl<B: Backend> Workspaces<B> {
    /// Deletes what a failed [`Workspaces::make`] created, as `made`
    /// records it: each checkout it started, even one that `worktree add`
    /// left locked or half made, each branch it created while that branch
    /// still points where the run created it and nothing else uses it, as
    /// [`Workspaces::branch_in_use`] says, its `AGENTS.md`, its marker
    /// and its directory. A branch that another process created is never touched.
    /// Each step is best effort, because the caller reports the failure
    /// that stopped the creation. The record is deleted only when every
    /// step succeeded, so `mxv remove` can finish a cleanup that failed.
    /// It returns whether every step succeeded.
    pub(crate) fn undo(&self, workspace: &Workspace, made: &MadeSoFar) -> bool {
        let mut clean = true;
        for (repository, reference) in &made.refs {
            clean &= self
                .backend
                .delete_ref(RefHolder::Repository(repository), reference.as_str())
                .is_ok();
        }
        for checkout in workspace.checkouts.iter().take(made.clones) {
            clean &= delete_clone(&checkout.path, &self.host).is_ok();
        }
        for (checkout, start) in workspace.checkouts.iter().zip(&made.branches) {
            if let Ok(Some(listed)) = self
                .backend
                .listed_checkout(&checkout.source, &checkout.path)
            {
                if listed.locked.as_deref() == Some(INITIALIZING) {
                    clean &= self
                        .backend
                        .unlock_checkout(&checkout.source, &checkout.path)
                        .is_ok();
                }
                clean &= self
                    .backend
                    .remove_checkout(&checkout.source, &checkout.path, true)
                    .is_ok();
            }
            clean &= self.backend.prune_checkouts(&checkout.source).is_ok();
            // The check comes right before the deletion, and a branch that it
            // cannot tell about stays.
            let start = start.as_ref().filter(|_| {
                let in_use = self.branch_in_use(&workspace.name, checkout);
                clean &= in_use.is_ok();
                !in_use.unwrap_or(true)
            });
            if let Some(start) = start {
                // A branch that is gone or has moved is not the one the run
                // created, so there is nothing of the run's to delete.
                clean &= self
                    .backend
                    .delete_branch_at(&checkout.source, &checkout.branch, start)
                    .is_ok()
                    || self
                        .backend
                        .branch_tip(&checkout.source, &checkout.branch)
                        .is_ok_and(|tip| tip.as_deref() != Some(start.as_str()));
            }
        }
        if made.manifest {
            clean &= match fs::remove_file(workspace.manifest_file()) {
                Ok(()) => true,
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            };
        }
        if made.agents {
            let agents = workspace.agents_file();
            clean &= match fs::remove_file(&agents) {
                Ok(()) => true,
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            };
        }
        if made.marker {
            clean &= crate::marker::delete(&workspace.path).is_ok();
        }
        if made.host {
            clean &= delete_directory(&workspace.path.join(self.host.host_dir())).is_ok();
        }
        if made.directory {
            clean &= match fs::remove_dir(&workspace.path) {
                Ok(()) => true,
                Err(error) => error.kind() == io::ErrorKind::NotFound,
            };
        }
        if clean && !made.record_not_ours {
            let _ = self.store.delete(&workspace.name);
        }
        clean
    }

    /// Reports whether something besides the workspace `name` uses the branch
    /// of its worktree `checkout`: a checkout of the repository at another
    /// path is on it, or the record of another workspace names it. Two
    /// workspaces of one repository can have one branch after an archive
    /// moved to a dated name.
    pub(crate) fn branch_in_use(
        &self,
        name: &WorkspaceName,
        checkout: &Checkout,
    ) -> Result<bool, Error> {
        let (source, branch) = (&checkout.source, &checkout.branch);
        // git prints a path without symbolic links, and the record can hold
        // one through them, such as `/var` on macOS.
        let own = checkout.path.canonicalize();
        let is_own = |path: &PathBuf| {
            *path == checkout.path
                || matches!((&own, path.canonicalize()), (Ok(own), Ok(path)) if *own == path)
        };
        let on = self.backend.checkouts_on(source, branch)?;
        if on.iter().any(|path| !is_own(path)) {
            return Ok(true);
        }
        let sharing = self.sharing(name, source)?;
        Ok(sharing.iter().any(|other| other.branch == *branch))
    }

    /// Returns each worktree of the repository `source` that the record of a
    /// workspace besides `name` names.
    pub(crate) fn sharing(
        &self,
        name: &WorkspaceName,
        source: &Path,
    ) -> Result<Vec<Checkout>, Error> {
        let mut found = Vec::new();
        for workspace in self.store.list()?.workspaces {
            if workspace.name == *name {
                continue;
            }
            for checkout in workspace.checkouts {
                // Two paths can lead to one repository, which then lists the
                // checkout.
                if checkout.made.is_worktree()
                    && (checkout.source == *source
                        || source.is_dir()
                            && (self.backend.listed_checkout(source, &checkout.path)?).is_some())
                {
                    found.push(checkout);
                }
            }
        }
        Ok(found)
    }
}
