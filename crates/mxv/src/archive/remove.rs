//! `mxv remove --archived`, which deletes an archive with its pins.

use crumbkit::{Prose, Run};
use multiverse::{
    Archive, ArchiveDeleted, ArchiveState, Lifecycle, Volumes, VolumesAsked, WorkspaceName,
};

use super::failure::{Asked, Given};
use super::{ArchiveFailure, archives, stopped, volumes_clause};
use crate::cli::RemoveArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::rows::RemovalResult;
use crate::verbs::{configured, parse_name};

/// Deletes the archive that `args` names.
pub(crate) fn remove(
    output: &mut Run,
    environment: &Environment,
    args: &RemoveArgs,
) -> Result<Prose<RemovalResult>, crumbkit::Error> {
    let name = parse_name(&args.name)?;
    let given = Given::remove(args, output.is_dry_run());
    let asked = Asked::new(environment, &name, given);
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let Some(archive) = records.read(&name).map_err(MxvFailure::from)? else {
        let path = environment.root()?.path.join(name.as_str());
        return Ok(Prose::new(RemovalResult::unchanged(
            &name,
            &path,
            true,
            output.is_dry_run(),
        )));
    };
    if archive.state != ArchiveState::Archived {
        return Err(ArchiveFailure::Unfinished {
            name: name.to_string(),
            finisher: asked.finisher(),
            lost: asked.lost(),
        }
        .into());
    }
    // The other record of a move that stopped names the same pins and tar.
    if let Some(other) = records.other_half(&archive).map_err(MxvFailure::from)? {
        return Err(half_moved(&name, &other).into());
    }
    let runs = environment.runs()?;
    // The archive's record holds the last copy of the workspace's stable
    // id, so its deletion deletes the workspace's Keychain items too.
    let lifecycle =
        Lifecycle::new(&workspaces, &records, &runs).with_forget(multiverse::forget_keychain);
    // A stopped restore whose directory holds the person's files refuses
    // before the question and in a dry run, as the removal itself would.
    let stopped = workspaces
        .stopped_restore(&archive)
        .map_err(MxvFailure::from)?;
    if args.delete_volumes {
        refuse_live_volumes(&lifecycle, &archive, given)?;
    }
    let (volumes, mut warnings) = archive_volumes(environment, &archive, args.delete_volumes)?;
    let names = volumes
        .as_ref()
        .map(|volumes| volumes.names())
        .unwrap_or_default();
    // The service data is a live workspace's while one has the archive's
    // stable id, and the deletion keeps it then.
    let services = if lifecycle
        .volumes_in_use(&archive)
        .map_err(MxvFailure::from)?
        .is_none()
    {
        crate::verbs::service_dir(environment, archive.workspace_id.as_ref())?
    } else {
        None
    };
    if output.is_dry_run() {
        return Ok(Prose::new(
            RemovalResult::of_archive(&archive, names, warnings, true)
                .with_services(services.as_deref())
                .with_stopped(&stopped),
        ));
    }
    let mut text = format!(
        "Delete the archive {name} and its pins? `mxv restore` cannot bring the workspace back afterwards."
    );
    text.push_str(&volumes_clause(&names));
    text.push_str(&crate::verbs::services_clause(services.as_deref()));
    text.push_str(crate::failures::removal::SECRETS_CLAUSE);
    text.push_str(&stopped::removal_clause(&stopped));
    crate::question::confirm(output, args.yes, &text)?;
    // The archive holds the only record of the volumes' stable id, so it
    // stays until the volumes are gone, and a failure can be tried again.
    // Under the lock, the library reads the archive again and deletes only
    // the archive that the question was about.
    let asked = VolumesAsked::new(names.clone()).with_stopped(stopped);
    let outcome = lifecycle
        .delete_archive(&archive, &asked)
        .map_err(MxvFailure::from)?;
    match outcome {
        ArchiveDeleted::Done(removed) => {
            warnings.extend(removed.warnings);
            Ok(Prose::new(
                RemovalResult::of_archive(&removed.archive, names, warnings, false)
                    .with_services(removed.services.as_deref())
                    .with_secrets(removed.secrets)
                    .with_stopped(&removed.stopped),
            ))
        }
        // Another run deleted the archive after the question.
        ArchiveDeleted::Unchanged => {
            let path = environment.root()?.path.join(name.as_str());
            Ok(Prose::new(RemovalResult::unchanged(
                &name, &path, true, false,
            )))
        }
        ArchiveDeleted::HalfMoved(other) => Err(half_moved(&name, &other).into()),
        ArchiveDeleted::VolumesInUse(workspace) => Err(ArchiveFailure::VolumesInUse {
            name: name.to_string(),
            workspace: workspace.to_string(),
            given,
        }
        .into()),
        ArchiveDeleted::Changed => Err(ArchiveFailure::Changed {
            given,
            name: name.to_string(),
        }
        .into()),
    }
}

/// Returns the failure of the removal of the archive `name`, whose move to a
/// dated name stopped and left the record `other` of the same archive.
fn half_moved(name: &WorkspaceName, other: &Archive) -> ArchiveFailure {
    ArchiveFailure::RenameUnfinished {
        name: name.to_string(),
        other: other.name.to_string(),
    }
}

/// Returns the failure when a live workspace has the stable id of
/// `archive`, because its docker volumes are then that workspace's.
fn refuse_live_volumes<B: multiverse::Backend>(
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
