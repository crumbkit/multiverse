//! Deletes what a creation that failed had made, and nothing else.

use std::fs;
use std::io;

use serde::{Deserialize, Serialize};

use super::Workspaces;
use super::remove::delete_clone;
use crate::backend::Backend;
use crate::record::Workspace;

/// What a run of [`Workspaces::make_clones`] created, so that
/// [`Workspaces::undo`] deletes that and nothing else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MadeSoFar {
    /// Whether the run created the workspace's directory.
    pub(crate) directory: bool,
    /// Whether the run wrote `AGENTS.md`.
    pub(crate) agents: bool,
    /// Whether the run wrote the marker `.deadband-workspace`.
    pub(crate) marker: bool,
    /// Whether the run wrote the workspace manifest.
    pub(crate) manifest: bool,
    /// The number of checkouts, in the record's order, whose clone the run
    /// started, which may have left a directory behind.
    pub(crate) clones: usize,
    /// Whether the record belongs to someone else, because the run did not
    /// write it. A restore writes the record last, so [`Workspaces::undo`]
    /// leaves whatever record has the name alone.
    #[serde(skip)]
    pub(crate) record_not_ours: bool,
}

impl<B: Backend> Workspaces<B> {
    /// Deletes what a failed creation or restore made, as `made` records it:
    /// each clone it started, its workspace manifest, its `AGENTS.md`, its
    /// marker and its directory. Each step is best effort, because the caller
    /// reports the failure that stopped the run. The record is deleted only
    /// when every step succeeded, so `mxv remove` can finish a cleanup that
    /// failed. It returns whether every step succeeded.
    pub(crate) fn undo(&self, workspace: &Workspace, made: &MadeSoFar) -> bool {
        let mut clean = true;
        for checkout in workspace.checkouts.iter().take(made.clones) {
            clean &= delete_clone(&checkout.path).is_ok();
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
}
