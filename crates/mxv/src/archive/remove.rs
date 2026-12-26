//! `mxv remove --archived`, which deletes an archive with its pins.

use crumbkit::{Prose, Run};
use multiverse::{Archive, ArchiveDeleted, ArchiveState, Lifecycle, VolumesAsked, WorkspaceName};

use super::delete::Deletion;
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
    // The plan refuses before the question and in a dry run, as the deletion
    // itself would.
    let Deletion {
        volumes: names,
        services,
        stopped,
        mut warnings,
    } = Deletion::plan(
        environment,
        &workspaces,
        &lifecycle,
        &archive,
        args.delete_volumes,
        given,
    )?;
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
