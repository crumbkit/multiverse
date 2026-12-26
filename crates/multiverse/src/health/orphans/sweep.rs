//! Deleting one item that no record names, or keeping it and saying why.

use std::fs;
use std::path::{Path, PathBuf};

use super::{Orphan, OrphanKind};
use crate::archive::Archives;
use crate::backend::Backend;
use crate::error::Error;
use crate::runs::{Forgotten, Runs};
use crate::store;
use crate::workspaces::{Workspaces, delete_directory};

/// The reason that [`Workspaces::sweep_orphan`] gives for an item that a
/// fresh listing no longer holds as it was.
pub(super) const CHANGED: &str = "another command changed it after mxv listed it";

/// Why [`Workspaces::sweep_orphan`] keeps an item that is only docker
/// volumes, when docker labels them with the id and none has a name that
/// phase gives a volume of the id.
const NOT_MXVS: &str = "docker holds no volume of it that mxv made";

/// Why [`Workspaces::sweep_orphan`] keeps service data of a recorded id.
pub const RUN_RECORD_REMAINS: &str = "phase still keeps a run record of its workspace id, which may name a server that has the data open, so `mxv repair --orphans` deletes it after it sweeps that run record";

/// Returns the reason that [`Workspaces::sweep_orphan`] gives for a run
/// record that names a container of `unit` which docker may still be
/// creating.
fn still_creating(unit: &str) -> String {
    format!(
        "docker may still be creating the container of {unit} for an interrupted `mxv up`; run `mxv repair --orphans` again in {} minutes",
        phase::CREATION_WAIT.as_secs() / 60
    )
}

/// The reason that [`Workspaces::sweep_orphan`] gives for a directory of
/// the archives without its own record, which it never deletes.
pub const UNRECORDED: &str = "mxv did not move it aside, or an archive that is running has not written its record yet, so mxv never deletes it";

/// What [`Workspaces::sweep_orphan`] did with one item. The enum is
/// exhaustive, so a caller that prints each outcome must handle a new one.
#[derive(Debug)]
pub enum Swept {
    /// The item is deleted, with the docker volumes that these names name.
    Deleted {
        /// The names of the docker volumes that the sweep deleted.
        volumes: Vec<String>,
    },
    /// The item stays, for the reasons that each sentence gives, such as
    /// that a fresh listing no longer holds it as it was.
    Kept(Vec<String>),
    /// The sweep began to change the item and failed, so part of it may be
    /// gone.
    PartlyDeleted {
        /// The item's paths that are gone.
        deleted: Vec<PathBuf>,
        /// Why the sweep stopped.
        error: Error,
    },
}

impl<B: Backend> Workspaces<B> {
    /// Deletes `orphan`, which [`Workspaces::orphans`] returned, and takes
    /// the lock of the name of run files first. It deletes only the paths
    /// and the docker volumes that `orphan` names, and keeps the whole item
    /// when a fresh listing no longer holds it, or holds a path or a volume
    /// of it that `orphan` does not name.
    ///
    /// Run files are deleted. phase's sweep stops what a run record names,
    /// and once phase removed the record, the named docker volumes that
    /// remain are deleted, and then the logs. Docker is asked only for an
    /// item of a listing that asked for volumes. Service data is deleted
    /// once phase keeps no run record of its id. A moved-aside archive is
    /// deleted and then its data directory, and a data directory is
    /// deleted. A directory of the archives without its own record is never
    /// deleted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of the lock, of the fresh listing and of reading
    /// the volumes of the id, which come before anything of the item
    /// changes. A failure after that returns
    /// [`Swept::PartlyDeleted`].
    pub fn sweep_orphan(
        &self,
        archives: &Archives,
        runs: &Runs,
        orphan: &Orphan,
    ) -> Result<Swept, Error> {
        self.same_host(archives)?;
        let _lock = match &orphan.kind {
            OrphanKind::Unrecorded => return Ok(Swept::Kept(vec![UNRECORDED.to_owned()])),
            OrphanKind::RunFiles { name } => Some(runs.lock(name)?),
            OrphanKind::RunRecord { .. }
            | OrphanKind::ServiceData { .. }
            | OrphanKind::MovedAside { .. }
            | OrphanKind::IgnoredFiles => None,
        };
        // The id whose volumes the listing asked docker for.
        let asked = if let OrphanKind::RunRecord { id, volumes, .. } = &orphan.kind {
            volumes.as_ref().map(|_| id)
        } else {
            None
        };
        let current = self
            .scan(archives, runs, asked.is_some(), false)?
            .iter()
            .any(|fresh| orphan.covers(fresh));
        if !current {
            return Ok(Swept::Kept(vec![CHANGED.to_owned()]));
        }
        // The volumes are read and compared before phase's sweep, so a
        // volume that nobody confirmed, or a docker that fails, leaves the
        // run record and what it names as they are.
        let volumes = asked.map(|id| runs.archived_volumes(id)).transpose()?;
        if let Some(volumes) = &volumes {
            if !orphan.names_all(&volumes.names()) {
                return Ok(Swept::Kept(vec![CHANGED.to_owned()]));
            }
            if volumes.is_empty() && orphan.paths().is_empty() {
                return Ok(Swept::Kept(vec![NOT_MXVS.to_owned()]));
            }
        }
        if let OrphanKind::ServiceData { id } = &orphan.kind
            && runs.has_run_record(id)
        {
            return Ok(Swept::Kept(vec![RUN_RECORD_REMAINS.to_owned()]));
        }
        let paths = orphan.paths();
        let swept = match &orphan.kind {
            OrphanKind::RunFiles { name } => runs.forget(name, None).map(|_| Vec::new()),
            OrphanKind::RunRecord { id, .. } => match runs.forget_id(id, volumes) {
                Ok(Forgotten::Held(held)) => return Ok(Swept::Kept(held)),
                Ok(Forgotten::Creating(unit)) => {
                    return Ok(Swept::Kept(vec![still_creating(&unit)]));
                }
                Ok(Forgotten::Done { volumes }) => Ok(volumes),
                Err(error) => Err(error),
            },
            OrphanKind::ServiceData { .. }
            | OrphanKind::MovedAside { .. }
            | OrphanKind::IgnoredFiles => paths
                .iter()
                .try_for_each(|path| delete(path))
                .map(|()| Vec::new()),
            OrphanKind::Unrecorded => return Ok(Swept::Kept(vec![UNRECORDED.to_owned()])),
        };
        Ok(match swept {
            Ok(volumes) => Swept::Deleted { volumes },
            Err(error) => Swept::PartlyDeleted {
                deleted: paths
                    .into_iter()
                    .filter(|path| fs::symlink_metadata(path).is_err())
                    .collect(),
                error,
            },
        })
    }
}

/// Deletes the directory `path` by file descriptor and syncs its parent.
fn delete(path: &Path) -> Result<(), Error> {
    delete_directory(path)?;
    if let Some(parent) = path.parent() {
        store::sync_dir(parent);
    }
    Ok(())
}
