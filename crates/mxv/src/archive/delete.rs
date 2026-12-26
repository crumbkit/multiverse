//! What the deletion of an archive deletes besides its record and its pins,
//! read before the question. `mxv remove --archived` and `mxv clean --expire`
//! both plan with it.

use std::path::PathBuf;

use multiverse::{Archive, Backend, Lifecycle, StoppedRestore, Volumes, Workspaces};

use super::ArchiveFailure;
use super::failure::Given;
use crate::environment::Environment;
use crate::failures::MxvFailure;

/// What the deletion of one archive deletes besides its record and its pins.
pub(crate) struct Deletion {
    /// The docker volumes, by name.
    pub(crate) volumes: Vec<String>,
    /// The directory of the service data, or `None` when there is none or a
    /// live workspace uses it.
    pub(crate) services: Option<PathBuf>,
    /// What a restore of the archive that stopped had made.
    pub(crate) stopped: StoppedRestore,
    /// A warning for each thing that stays.
    pub(crate) warnings: Vec<String>,
}

impl Deletion {
    /// Reads what the deletion of `archive` deletes, with its docker volumes
    /// when `delete_volumes` is set, and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the refusals that the deletion itself would give: a stopped
    /// restore whose directory holds the person's files, and, with
    /// `delete_volumes`, volumes that a live workspace uses and a docker that
    /// does not answer.
    pub(crate) fn plan<B: Backend>(
        environment: &Environment,
        workspaces: &Workspaces<B>,
        lifecycle: &Lifecycle<'_, B>,
        archive: &Archive,
        delete_volumes: bool,
        given: Given,
    ) -> Result<Self, crumbkit::Error> {
        let stopped = workspaces
            .stopped_restore(archive)
            .map_err(MxvFailure::from)?;
        if delete_volumes {
            refuse_live_volumes(lifecycle, archive, given)?;
        }
        let (volumes, warnings) = archive_volumes(environment, archive, delete_volumes)?;
        // The service data is a live workspace's while one has the archive's
        // stable id, and the deletion keeps it then.
        let services = if lifecycle
            .volumes_in_use(archive)
            .map_err(MxvFailure::from)?
            .is_none()
        {
            crate::verbs::service_dir(environment, archive.workspace_id.as_ref())?
        } else {
            None
        };
        Ok(Self {
            volumes: volumes.map(|volumes| volumes.names()).unwrap_or_default(),
            services,
            stopped,
            warnings,
        })
    }
}

/// Returns the failure when a live workspace has the stable id of
/// `archive`, because its docker volumes are then that workspace's.
fn refuse_live_volumes<B: Backend>(
    lifecycle: &Lifecycle<'_, B>,
    archive: &Archive,
    given: Given,
) -> Result<(), crumbkit::Error> {
    match lifecycle
        .volumes_in_use(archive)
        .map_err(MxvFailure::from)?
    {
        Some(workspace) => Err(ArchiveFailure::VolumesInUse {
            name: archive.name.to_string(),
            workspace: workspace.to_string(),
            given,
        }
        .into()),
        None => Ok(()),
    }
}

/// Returns the volumes of `archive` that `delete` asks to delete, and the
/// warning about volumes that stay. A docker that does not answer becomes
/// a warning when no volume is to be deleted, because the removal of the
/// archive does not depend on it, and a failure when the person asked for
/// the deletion.
fn archive_volumes(
    environment: &Environment,
    archive: &Archive,
    delete: bool,
) -> Result<(Option<Volumes>, Vec<String>), crumbkit::Error> {
    let Some(id) = archive
        .workspace_id
        .as_ref()
        .filter(|_| archive.containers_ran)
    else {
        return Ok((None, Vec::new()));
    };
    let found = environment
        .runs()
        .and_then(|runs| runs.archived_volumes(id).map_err(MxvFailure::from));
    match found {
        Ok(volumes) if delete => Ok((Some(volumes), Vec::new())),
        Ok(volumes) if volumes.is_empty() => Ok((None, Vec::new())),
        Ok(volumes) => Ok((
            None,
            vec![format!(
                "the docker volumes {} stay; `--delete-volumes` deletes them",
                crate::question::listed(&volumes.names())
            )],
        )),
        Err(failure) if delete => Err(failure.into()),
        Err(failure) => Ok((
            None,
            vec![format!(
                "mxv could not read the workspace's docker volumes, which stay: {failure}"
            )],
        )),
    }
}
