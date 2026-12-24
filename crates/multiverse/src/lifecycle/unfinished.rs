//! The steps of a removal after the workspace's record is deleted, and what
//! remains when one of them fails.

use std::path::PathBuf;

use super::{Lifecycle, RemovalDone, Removed};
use crate::error::Error;
use crate::record::Workspace;
use crate::runs::{Runs, Volumes};
use crate::workspaces::Removal;

/// A step of a removal after the deletion of the workspace's record, in the
/// order in which [`Lifecycle::remove`] runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalStep {
    /// The deletion of the run files.
    RunFiles,
    /// The deletion of the docker volumes.
    Volumes,
    /// The deletion of the directory of the service data.
    ServiceData,
}

/// What a removal left because a step failed after the workspace's record
/// was deleted: what the failed step and the steps after it would have
/// deleted. `mxv repair --orphans` finds each by the workspace's name or
/// stable id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftovers {
    /// The directory of the run files, or `None` when the removal deleted
    /// them.
    pub run_files: Option<PathBuf>,
    /// Phase's run record and directory of logs of the workspace's stable
    /// id, those that exist, when the deletion of the run files failed.
    /// Unlike `run_files`, `mxv repair --orphans` finds them by the id.
    pub phase: Vec<PathBuf>,
    /// The docker names of the volumes, or none when the workspace had none
    /// or the removal deleted them.
    pub volumes: Vec<String>,
    /// The directory of the service data, such as the PostgreSQL cluster
    /// and its secret, or `None` when the workspace had none.
    pub services: Option<PathBuf>,
}

impl Leftovers {
    /// Returns what remains of `workspace`, whose docker volumes were
    /// `volumes`, after `step` failed. The directory of the service data
    /// counts as remaining when its own deletion failed, or when mxv cannot
    /// tell whether it exists.
    pub(super) fn after(
        runs: &Runs,
        step: RemovalStep,
        workspace: &Workspace,
        volumes: Vec<String>,
    ) -> Self {
        let services = workspace
            .id
            .as_ref()
            .and_then(|id| runs.service_data(id))
            .map(|data| data.dir().to_path_buf())
            .filter(|dir| step == RemovalStep::ServiceData || dir.try_exists().unwrap_or(true));
        let (run_files, volumes) = match step {
            RemovalStep::RunFiles => (Some(runs.workspace_dir(&workspace.name)), volumes),
            RemovalStep::Volumes => (None, volumes),
            RemovalStep::ServiceData => (None, Vec::new()),
        };
        let phase = workspace
            .id
            .as_ref()
            .filter(|_| run_files.is_some())
            .map(|id| runs.phase_paths(id))
            .unwrap_or_default();
        Self {
            run_files,
            phase,
            volumes,
            services,
        }
    }
}

/// A removal that deleted the workspace's checkouts and record and then
/// failed.
#[derive(Debug)]
#[non_exhaustive]
pub struct UnfinishedRemoval {
    /// What the removal did to the checkouts and the record.
    pub removal: Removal,
    /// The step that failed.
    pub step: RemovalStep,
    /// What the failed step and the steps after it left.
    pub left: Leftovers,
    /// Why the step failed.
    pub error: Error,
}

impl<B> Lifecycle<'_, B> {
    /// Deletes what remains of the workspace whose checkouts and record
    /// `removal` deleted: its run files, its docker volumes `volumes` and
    /// its service data. The caller holds the workspace's lock.
    pub(super) fn delete_rest(
        &self,
        removal: Removal,
        volumes: Volumes,
        secrets: usize,
    ) -> Removed {
        let names = volumes.names();
        match self.run_rest(&removal.workspace, volumes) {
            Ok((held, services)) => Removed::Done(RemovalDone {
                removal,
                held,
                services,
                secrets,
            }),
            Err((step, error)) => Removed::Unfinished(Box::new(UnfinishedRemoval {
                left: Leftovers::after(self.runs, step, &removal.workspace, names),
                removal,
                step,
                error,
            })),
        }
    }

    /// Runs the steps of [`Lifecycle::delete_rest`], and returns why phase
    /// kept the run record and the directory of the deleted service data,
    /// or the step that failed and its error.
    fn run_rest(
        &self,
        workspace: &Workspace,
        volumes: Volumes,
    ) -> Result<(Vec<String>, Option<PathBuf>), (RemovalStep, Error)> {
        let checkpoint = self.workspaces.checkpoint;
        let id = workspace.id.as_ref();
        let held = checkpoint("removed")
            .and_then(|()| self.runs.forget(&workspace.name, id))
            .map_err(|error| (RemovalStep::RunFiles, error))?;
        checkpoint("forgotten")
            .and_then(|()| {
                if volumes.is_empty() {
                    Ok(())
                } else {
                    self.runs.delete_volumes(volumes)
                }
            })
            .map_err(|error| (RemovalStep::Volumes, error))?;
        // Every unit has stopped, so nothing has the cluster open.
        let services = checkpoint("volumes")
            .and_then(|()| id.map_or(Ok(None), |id| self.runs.delete_service_data(id)))
            .and_then(|services| checkpoint("services").map(|()| services))
            .map_err(|error| (RemovalStep::ServiceData, error))?;
        Ok((held, services))
    }
}
