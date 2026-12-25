//! Finds and deletes the docker volumes of a workspace, and keeps the note
//! that says its containers ran, so it may have some.

use std::collections::BTreeSet;
use std::fs;

use phase::WorkspaceId;
use phase::container::{
    VolumeKey, WorkspaceVolumes, app_volume_labels, app_volume_name, app_volumes,
    delete_app_volumes, volume_exists,
};

use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::runs::{RenamedVolume, Runs};
use crate::store;

/// The file of a workspace's run directory that says phase has run one of
/// its containers, so its data volumes may exist. mxv runs no docker
/// command for the volumes of a workspace without it.
const CONTAINERS_RAN: &str = ".containers";

/// The docker volumes of a workspace that a removal deletes, which only
/// [`Runs::volumes`] returns, after it checked that each one is the
/// workspace's. [`Runs::delete_volumes`] deletes them from that workspace
/// alone.
#[derive(Debug, PartialEq, Eq)]
pub struct Volumes {
    /// The volumes of the workspace's container apps.
    apps: WorkspaceVolumes,
}

impl Volumes {
    /// Returns the volumes' docker names, in name order.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.apps.names()
    }

    /// Reports whether the workspace has no volume to delete.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.apps.names().is_empty()
    }
}

impl Runs {
    /// Returns each volume of a container in the `mxv.toml` of `workspace`'s
    /// one checkout for which phase holds a docker volume under the name
    /// without a prefix. Adding a second checkout renames such a volume to
    /// `<prefix>-<volume>`, so the container would start on an empty
    /// volume and the old one would hold its data unused. A workspace with
    /// several finished checkouts, one that has never run, and one that
    /// reads a workspace manifest in place of its checkout's `mxv.toml`
    /// return none.
    ///
    /// # Errors
    ///
    /// Returns the docker errors of looking up a volume.
    pub fn renamed_volumes(&self, workspace: &Workspace) -> Result<Vec<RenamedVolume>, Error> {
        // An unfinished checkout never ran, so the workspace ran as the
        // checkouts that have a commit.
        let mut workspace = workspace.clone().with_host(&self.host);
        workspace
            .checkouts
            .retain(|checkout| checkout.commit.is_some());
        // A workspace manifest's volumes keep their names after `add`, so
        // only a workspace that reads its checkout's own file has volumes
        // to rename.
        if workspace.has_several_checkouts()
            || workspace.manifest_inputs().source() != crate::lookup::ManifestSource::Repository
        {
            return Ok(Vec::new());
        }
        let (Some(checkout), Some(id)) = (workspace.checkouts.first(), workspace.id.as_ref())
        else {
            return Ok(Vec::new());
        };
        let Ok(Some(own)) = Manifest::read_as(&checkout.path, &workspace.names) else {
            return Ok(Vec::new());
        };
        let volumes: BTreeSet<&String> = own
            .containers
            .values()
            .flat_map(|container| container.volumes.keys())
            .collect();
        let prefix = crate::lookup::checkout_prefix(&checkout.name);
        let mut renamed = Vec::new();
        for volume in volumes {
            let moved = crate::lookup::prefixed(&prefix, volume);
            let (Ok(key), Ok(moved_key)) = (VolumeKey::new(volume), VolumeKey::new(&moved)) else {
                continue;
            };
            let (Some(old), Some(new)) = (
                app_volume_name(&self.phase, id, &key),
                app_volume_name(&self.phase, id, &moved_key),
            ) else {
                continue;
            };
            if volume_exists(&old)? {
                renamed.push(RenamedVolume {
                    volume: volume.clone(),
                    old,
                    new,
                    labels: app_volume_labels(&self.phase, id, &moved_key),
                });
            }
        }
        Ok(renamed)
    }

    /// Returns each workspace id that docker labels a data volume of this
    /// phase with, with the names of those volumes, in id order, whether or
    /// not phase keeps a run record or logs of it, from one `docker volume
    /// ls`. A volume that another state directory's phase made is left out.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DockerMissing`], [`Error::DockerUnavailable`] and
    /// [`Error::DockerFailed`].
    pub(crate) fn volume_ids(&self) -> Result<Vec<(WorkspaceId, Vec<String>)>, Error> {
        Ok(phase::container::labelled_volumes(&self.phase)?)
    }

    /// Returns the volumes of `workspace` that a removal deletes: the data
    /// volumes of its container apps, which docker labels with its stable
    /// id. It runs no docker command for a workspace without a stable id.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DockerMissing`], [`Error::DockerUnavailable`] and
    /// [`Error::DockerFailed`].
    pub fn volumes(&self, workspace: &Workspace) -> Result<Volumes, Error> {
        let ran = self
            .workspace_dir(&workspace.name)
            .join(CONTAINERS_RAN)
            .exists();
        let apps = match &workspace.id {
            Some(id) if ran => app_volumes(&self.phase, id)?,
            _ => WorkspaceVolumes::default(),
        };
        Ok(Volumes { apps })
    }

    /// Reports whether any container of the workspace `name` has run, so
    /// docker may hold volumes labelled with its stable id.
    #[must_use]
    pub fn containers_ran(&self, name: &WorkspaceName) -> bool {
        self.workspace_dir(name).join(CONTAINERS_RAN).exists()
    }

    /// Notes that containers of the workspace `name` have run, for an `up`
    /// that starts a container app and for a workspace that a restore
    /// rebuilt, so its volumes count. It creates the run directory when it
    /// is missing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the note cannot be written.
    pub fn remember_containers(&self, name: &WorkspaceName) -> Result<(), Error> {
        let dir = self.workspace_dir(name);
        fs::create_dir_all(&dir).map_err(|source| Error::Unwritable {
            path: dir.clone(),
            source,
        })?;
        store::replace_file(&dir.join(CONTAINERS_RAN), b"")
    }

    /// Returns the docker volumes of an archived workspace, which docker
    /// labels with its stable id `id`. The archive deleted its run
    /// directory, so this lookup does not need the note that containers ran.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DockerMissing`], [`Error::DockerUnavailable`] and
    /// [`Error::DockerFailed`].
    pub fn archived_volumes(&self, id: &WorkspaceId) -> Result<Volumes, Error> {
        Ok(Volumes {
            apps: app_volumes(&self.phase, id)?,
        })
    }

    /// Deletes `volumes`, which [`Runs::volumes`] returned for one
    /// workspace, after it checked each one again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DockerForeign`], [`Error::DockerMissing`],
    /// [`Error::DockerUnavailable`] and [`Error::DockerFailed`].
    pub fn delete_volumes(&self, volumes: Volumes) -> Result<(), Error> {
        delete_app_volumes(volumes.apps)?;
        Ok(())
    }
}
