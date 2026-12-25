//! The state that no record names, which
//! [`Workspaces::orphans`](crate::Workspaces::orphans) finds and
//! [`Workspaces::sweep_orphan`](crate::Workspaces::sweep_orphan) deletes:
//! the run files of a name and phase's run record and logs of a workspace
//! id that no record holds and its service data, an archive that a repair
//! moved aside, a data directory of ignored files whose archive is gone,
//! and a directory of the archives without its own record.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;
use std::path::{Path, PathBuf};

use phase::WorkspaceId;

use crate::archive::{Archive, ArchiveRecords, ArchiveState, Archives};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::runs::Runs;
use crate::workspaces::Workspaces;

mod sweep;

pub use sweep::{RUN_RECORD_REMAINS, Swept, UNRECORDED};

/// One item that no record names. A sweep of it deletes only the paths and
/// the docker volumes that it names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Orphan {
    /// What the item is.
    pub kind: OrphanKind,
    /// Where it is: the directory, or the first of a run record's paths.
    pub path: PathBuf,
    /// The bytes that deleting it frees, so that a person decides about it
    /// by its size. The fresh listing that a sweep makes leaves it 0.
    pub bytes: u64,
}

/// What an [`Orphan`] is. The enum is exhaustive, so a caller that prints
/// each kind must handle a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrphanKind {
    /// The run files of a name that no workspace record holds, such as
    /// those that a removal left when it stopped after it deleted the
    /// record. They are mxv's own derived state.
    RunFiles {
        /// The name.
        name: WorkspaceName,
    },
    /// phase's run record and logs, and with `--delete-volumes` the docker
    /// data volumes, of a workspace id that no workspace or archive record
    /// holds. phase's sweep stops what the record names before the record,
    /// the volumes and the logs are deleted. A removal that stopped after
    /// it forgot the id and before it deleted the volumes leaves only the
    /// volumes, and then the item's path is the first volume's name.
    RunRecord {
        /// The id.
        id: WorkspaceId,
        /// The run record and the directory of logs, those that exist.
        paths: Vec<PathBuf>,
        /// The names of the data volumes, in name order, or `None` for a
        /// listing without `--delete-volumes`, which asks docker nothing.
        volumes: Option<Vec<String>>,
    },
    /// The service data, such as a PostgreSQL cluster, of a workspace id
    /// that no workspace or archive record holds, which a removal that
    /// stopped after its record leaves. A sweep waits until phase keeps no
    /// run record of the id, so no server has it open.
    ServiceData {
        /// The id.
        id: WorkspaceId,
    },
    /// An archive that `mxv repair NAME` moved aside to `.<name>.<id>`,
    /// because its pins were gone. It holds the only copies of the
    /// workspace's root files.
    MovedAside {
        /// The data directory of its ignored files, or `None` when it has
        /// none.
        data: Option<PathBuf>,
    },
    /// A data directory of ignored files whose archive id no record names,
    /// such as the one of a moved-aside archive whose directory a person
    /// deleted by hand. It holds the only copies of those files.
    IgnoredFiles,
    /// A directory of the archives without its own record: a hidden one
    /// that holds no record or another archive's, or one of a name that
    /// holds no record. An archive that is running makes its directory
    /// before it writes its record, so such a directory is only named and
    /// never deleted.
    Unrecorded,
}

impl Orphan {
    /// Returns every path that a sweep of the item deletes, in the order
    /// that it deletes them. It is empty for an item that is only docker
    /// volumes.
    #[must_use]
    pub fn paths(&self) -> Vec<PathBuf> {
        match &self.kind {
            OrphanKind::RunRecord { paths, .. } => paths.clone(),
            OrphanKind::MovedAside { data } => std::iter::once(self.path.clone())
                .chain(data.clone())
                .collect(),
            OrphanKind::RunFiles { .. }
            | OrphanKind::ServiceData { .. }
            | OrphanKind::IgnoredFiles
            | OrphanKind::Unrecorded => vec![self.path.clone()],
        }
    }

    /// Returns the docker volumes that a sweep of the item deletes, in name
    /// order.
    #[must_use]
    pub fn volumes(&self) -> &[String] {
        match &self.kind {
            OrphanKind::RunRecord { volumes, .. } => volumes.as_deref().unwrap_or_default(),
            OrphanKind::RunFiles { .. }
            | OrphanKind::ServiceData { .. }
            | OrphanKind::MovedAside { .. }
            | OrphanKind::IgnoredFiles
            | OrphanKind::Unrecorded => &[],
        }
    }

    /// Reports whether `fresh`, from a later listing, is this item and
    /// holds no path and no docker volume that this item does not name. A
    /// path or a volume that is gone since does not matter.
    fn covers(&self, fresh: &Self) -> bool {
        let same = match (&self.kind, &fresh.kind) {
            (OrphanKind::RunRecord { id, .. }, OrphanKind::RunRecord { id: other, .. }) => {
                id == other
            }
            (kind, other) => discriminant(kind) == discriminant(other) && self.path == fresh.path,
        };
        let paths = self.paths();
        same && fresh.paths().iter().all(|path| paths.contains(path))
            && self.names_all(fresh.volumes())
    }

    /// Reports whether this item names each docker volume of `volumes`.
    fn names_all(&self, volumes: &[String]) -> bool {
        volumes.iter().all(|name| self.volumes().contains(name))
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns each item that no record names, in the order of the kinds
    /// of [`OrphanKind`], each kind in path order, with their sizes: the
    /// run files of each name, and phase's run record and the service data
    /// of each id, that no record holds, each archive that a repair moved
    /// aside and each data
    /// directory that no archive names, and each directory of the archives
    /// without its own record. It writes nothing and takes no lock.
    ///
    /// The run files of a name whose archive has not finished are left
    /// out, because `mxv archive -w` deletes them. With `volumes`, it also
    /// asks docker for the data volumes of each id that no record holds and
    /// that phase keeps nothing of.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the read error of the first workspace or archive record that
    /// cannot be read, a moved-aside one included, because such a record
    /// may name what would otherwise look orphaned, the errors of reading
    /// the directories, and with `volumes` the docker errors.
    pub fn orphans(
        &self,
        archives: &Archives,
        runs: &Runs,
        volumes: bool,
    ) -> Result<Vec<Orphan>, Error> {
        self.same_host(archives)?;
        self.scan(archives, runs, volumes, true)
    }

    /// Returns what [`Workspaces::orphans`] returns, with each size
    /// measured only when `sized`.
    fn scan(
        &self,
        archives: &Archives,
        runs: &Runs,
        volumes: bool,
        sized: bool,
    ) -> Result<Vec<Orphan>, Error> {
        // What may hold an orphan is read before the records. Each command
        // that makes such a thing writes its record first, except one that
        // holds the lock of the name, which a sweep of run files takes.
        let leftovers = archives.leftovers()?;
        let ids = runs.phase_ids()?;
        let service_ids = runs.service_ids()?;
        let labelled = if volumes {
            Some(runs.volume_ids()?)
        } else {
            None
        };
        let run_dirs = runs.run_dirs()?;
        let workspaces = self.store.list()?;
        if let Some(problem) = workspaces.problems.into_iter().next() {
            return Err(problem);
        }
        let workspaces = workspaces.workspaces;
        let records = readable(archives.list()?)?;
        let size = |path: &Path| {
            if sized {
                crate::disk::freeable(path)
            } else {
                0
            }
        };
        let mut items = Vec::new();
        for (name, path) in run_dirs {
            let named = workspaces.iter().any(|workspace| workspace.name == name)
                || records
                    .iter()
                    .any(|archive| archive.name == name && archive.state != ArchiveState::Archived);
            if !named {
                items.push(Orphan {
                    bytes: size(&path),
                    kind: OrphanKind::RunFiles { name },
                    path,
                });
            }
        }
        let known: BTreeSet<&WorkspaceId> = workspaces
            .iter()
            .filter_map(|workspace| workspace.id.as_ref())
            .chain(
                records
                    .iter()
                    .chain(leftovers.aside.iter().map(|(_, record)| record))
                    .filter_map(|archive| archive.workspace_id.as_ref()),
            )
            .collect();
        let mut labelled: BTreeMap<WorkspaceId, Vec<String>> =
            labelled.into_iter().flatten().collect();
        let unknown: BTreeSet<WorkspaceId> = ids
            .into_iter()
            .chain(labelled.keys().cloned())
            .filter(|id| !known.contains(id))
            .collect();
        let services: Vec<Orphan> = (service_ids.into_iter())
            .filter(|(id, _)| !known.contains(id))
            .map(|(id, path)| Orphan {
                bytes: size(&path),
                kind: OrphanKind::ServiceData { id },
                path,
            })
            .collect();
        for id in unknown {
            let paths = runs.phase_paths(&id);
            let named = labelled.remove(&id).unwrap_or_default();
            let Some(path) = paths
                .first()
                .cloned()
                .or_else(|| named.first().map(PathBuf::from))
            else {
                continue;
            };
            let bytes = paths.iter().map(|path| size(path)).sum();
            let volumes = volumes.then_some(named);
            items.push(Orphan {
                kind: OrphanKind::RunRecord { id, paths, volumes },
                path,
                bytes,
            });
        }
        items.extend(services);
        let mut aside_ids = BTreeSet::new();
        for (path, record) in &leftovers.aside {
            let data = Some(archives.data_of(&record.id)).filter(|data| data.is_dir());
            aside_ids.insert(record.id.as_str());
            let bytes = size(path).saturating_add(data.as_deref().map_or(0, size));
            items.push(Orphan {
                kind: OrphanKind::MovedAside { data },
                path: path.clone(),
                bytes,
            });
        }
        let live: BTreeSet<&str> = records.iter().map(|archive| archive.id.as_str()).collect();
        for (id, path) in &leftovers.data {
            if live.contains(id.as_str()) || aside_ids.contains(id.as_str()) {
                continue;
            }
            items.push(Orphan {
                kind: OrphanKind::IgnoredFiles,
                path: path.clone(),
                bytes: size(path),
            });
        }
        for path in leftovers.unrecorded {
            items.push(Orphan {
                kind: OrphanKind::Unrecorded,
                bytes: size(&path),
                path,
            });
        }
        Ok(items)
    }
}

/// Returns the archives of `records`, or the first error of a record that
/// cannot be read.
fn readable(records: ArchiveRecords) -> Result<Vec<Archive>, Error> {
    match records.problems.into_iter().next() {
        Some(problem) => Err(problem),
        None => Ok(records.archives),
    }
}

#[cfg(test)]
mod tests;
