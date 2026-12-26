//! `mxv restore`, from the plan and the question to the rebuilt workspace.

use std::path::PathBuf;

use crumbkit::{Prose, Run};
use multiverse::{
    Archive, ArchiveDeleted, Archives, Git, Lifecycle, Restoration, RestorePlanned, VolumesAsked,
    Workspace, WorkspaceName, Workspaces,
};

use super::failure::{Asked, Given};
use super::restore_result::{LostPinRow, PutBackRow, RestoreResult, port_rows, restored_checkouts};
use super::{RestoreArgs, archives, stopped};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::rows::LifecycleState;
use crate::verbs::{configured, parse_name};

/// Returns the result of a restore of `name`, which a workspace already
/// holds. When an earlier restore stopped before it deleted the archive
/// `stale`, which has the workspace's stable id, the run asks and then
/// deletes it with its pins under the workspace's lock, as `mxv repair`
/// does, because the workspace holds every commit again. Under the lock
/// it plans the restore again, and deletes the archive only when the plan
/// still names the same one as stale.
fn restored_already(
    output: &mut Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    records: &Archives,
    name: &WorkspaceName,
    args: &RestoreArgs,
    stale: Option<Box<Archive>>,
) -> Result<Prose<RestoreResult>, crumbkit::Error> {
    let pins = |archive: &Archive| -> Vec<String> {
        archive
            .checkouts
            .iter()
            .map(|checkout| checkout.pin.clone())
            .collect()
    };
    let path = workspaces
        .find(name)
        .map_err(MxvFailure::from)?
        .map_or_else(|| PathBuf::from(name.as_str()), |workspace| workspace.path);
    let given = Given::restore(args, output.is_dry_run());
    let refused = Asked::new(environment, name, given);
    let mut stale_pins = None;
    let mut warnings = Vec::new();
    if let Some(confirmed) = stale {
        stale_pins = Some(pins(&confirmed));
        if !output.is_dry_run() {
            let question = format!(
                "The workspace {name} is already restored. Delete the archive record that an earlier restore left, with its pins?"
            );
            crate::question::confirm(output, args.yes, &question)?;
            let lock = processes::lock(environment, name)?;
            let runs = environment.runs()?;
            let lifecycle = Lifecycle::new(workspaces, records, &runs);
            stale_pins = match workspaces
                .plan_restore(records, name, restore_options(args))
                .map_err(|error| refused.restore_error(error))?
            {
                RestorePlanned::Unchanged { stale: Some(again) } if again.id == confirmed.id => {
                    // The record is read again under the lock, so a stale
                    // archive that another run replaced is not deleted.
                    match lifecycle
                        .delete_archive_held(&lock, &again, &VolumesAsked::default())
                        .map_err(MxvFailure::from)?
                    {
                        ArchiveDeleted::Done(removed) => {
                            warnings = removed.warnings;
                            Some(pins(&removed.archive))
                        }
                        ArchiveDeleted::Unchanged => None,
                        ArchiveDeleted::Changed
                        | ArchiveDeleted::HalfMoved(_)
                        | ArchiveDeleted::VolumesInUse(_) => {
                            return Err(refused.restore_changed());
                        }
                    }
                }
                // Another run deleted the archive after the question.
                RestorePlanned::Unchanged { stale: None } => None,
                RestorePlanned::Refused(refusal) => {
                    return Err(refused.restore_refusal(refusal).into());
                }
                RestorePlanned::Unchanged { .. } | RestorePlanned::Ready(_) => {
                    return Err(refused.restore_changed());
                }
            };
            drop(lock);
        }
    }
    Ok(Prose::new(RestoreResult {
        state: LifecycleState::Unchanged,
        name: name.to_string(),
        path: path.display().to_string(),
        directory_deleted: None,
        stale: stale_pins.is_some(),
        stale_pins: stale_pins.unwrap_or_default(),
        checkouts: Vec::new(),
        put_back: Vec::new(),
        lost: Vec::new(),
        lost_pins: Vec::new(),
        ports: Vec::new(),
        missing_mirrors: Vec::new(),
        warnings,
        planned: output.is_dry_run(),
    }))
}

/// Returns `result`, the result of a restore of `name` that found the
/// workspace already restored, after it syncs the proxy as a full restore
/// does, unless the run is a dry run.
fn synced_rerun(
    output: &Run,
    environment: &Environment,
    name: &WorkspaceName,
    result: Result<Prose<RestoreResult>, crumbkit::Error>,
    served: &mut crate::proxy::Served,
) -> Result<Prose<RestoreResult>, crumbkit::Error> {
    let result = result?;
    if !output.is_dry_run() {
        sync_after_restore(environment, name, served)?;
    }
    Ok(result)
}

/// Serves the routes of the restored workspace `name`, and starts the
/// proxy when they need it. A restore that finds its work already done
/// syncs too, because an earlier run may have stopped after it wrote the
/// workspace's record and before it synced. The sync runs after the lock
/// is released, which is harmless because it reads every record again
/// under the proxy's own lock. Returns the workspace's record.
fn sync_after_restore(
    environment: &Environment,
    name: &WorkspaceName,
    served: &mut crate::proxy::Served,
) -> Result<Option<Workspace>, crumbkit::Error> {
    let store = multiverse::Store::new(environment.records()?);
    let workspace = store.read(name).map_err(MxvFailure::from)?;
    if let Some(workspace) = &workspace {
        crate::proxy::sync(
            environment,
            &store,
            workspace,
            multiverse::SyncMode::Start,
            served,
        );
    }
    Ok(workspace)
}

/// Returns what `args` allows the restore to do.
fn restore_options(args: &RestoreArgs) -> multiverse::RestoreOptions {
    multiverse::RestoreOptions::new(args.force, args.from_origin)
}

/// Restores the workspace that `args` names.
pub(crate) fn restore(
    output: &mut Run,
    environment: &Environment,
    args: &RestoreArgs,
    served: &mut crate::proxy::Served,
) -> Result<Prose<RestoreResult>, crumbkit::Error> {
    let name = parse_name(&args.name)?;
    let given = Given::restore(args, output.is_dry_run());
    let refused = Asked::new(environment, &name, given);
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let runs = environment
        .runs()?
        .with_port_range(environment.port_range()?);
    let plan = match workspaces
        .plan_restore(&records, &name, restore_options(args))
        .map_err(|error| refused.restore_error(error))?
    {
        RestorePlanned::Ready(plan) => *plan,
        RestorePlanned::Unchanged { stale } => {
            let result = restored_already(
                output,
                environment,
                &workspaces,
                &records,
                &name,
                args,
                stale,
            );
            return synced_rerun(output, environment, &name, result, served);
        }
        RestorePlanned::Refused(refusal) => {
            return Err(refused.restore_refusal(refusal).into());
        }
    };
    let store = multiverse::Store::new(environment.records()?);
    if output.is_dry_run() {
        let ports = runs
            .planned_ports(&plan.archive.workspace(), &store)
            .map_err(MxvFailure::from)?;
        return Ok(Prose::new(RestoreResult {
            state: LifecycleState::Planned,
            name: name.to_string(),
            path: plan.archive.path.display().to_string(),
            directory_deleted: stopped::deleted_directory(&plan.stopped),
            stale_pins: Vec::new(),
            stale: false,
            checkouts: restored_checkouts(&plan.archive),
            put_back: plan
                .archive
                .checkouts
                .iter()
                .map(|checkout| PutBackRow::planned(checkout, &plan.archive.ignored))
                .filter(|row| !row.is_empty())
                .collect(),
            lost: Vec::new(),
            lost_pins: Vec::new(),
            ports: port_rows(ports),
            missing_mirrors: plan.missing_mirrors,
            warnings: stopped::restore_notes(&plan.archive, &plan.stopped),
            planned: true,
        }));
    }
    let question = stopped::restore_question(&plan.archive, &plan.stopped);
    crate::question::confirm(output, args.yes, &question)?;
    // The library takes the lock after the question, so a prompt holds up
    // nobody, plans again under it and holds it to the last write.
    let archive = plan.archive.clone();
    let missing_mirrors = plan.missing_mirrors.clone();
    let restored = match Lifecycle::new(&workspaces, &records, &runs)
        .restore(&plan)
        .map_err(|error| refused.restore_error(error))?
    {
        Restoration::Done(restored) => *restored,
        // Another run restored the workspace after the question, so the
        // result is the one of a restore that finds nothing to do.
        Restoration::Unchanged => {
            let result = restored_already(
                output,
                environment,
                &workspaces,
                &records,
                &name,
                args,
                None,
            );
            return synced_rerun(output, environment, &name, result, served);
        }
        Restoration::Changed => {
            return Err(refused.restore_changed());
        }
        Restoration::Refused(refusal) => return Err(refused.restore_refusal(refusal).into()),
        Restoration::Unrestored { stopped, why } => {
            return Err(stopped::unrestored(&refused, &stopped, *why));
        }
    };
    let failed = |failure| stopped::after_deletion(&restored.stopped, failure);
    if let Some(workspace) = sync_after_restore(environment, &name, served).map_err(failed)? {
        crate::preflight::announce(environment, &workspace);
    }
    let lost_pins = restored.lost_pins.clone();
    // A restore from origin may start a checkout at another commit than
    // the archived one.
    let mut checkouts = restored_checkouts(&archive);
    for (row, rebuilt) in checkouts.iter_mut().zip(&restored.workspace.checkouts) {
        if let Some(commit) = &rebuilt.commit {
            row.commit.clone_from(commit);
        }
    }
    Ok(Prose::new(RestoreResult {
        state: LifecycleState::Done,
        name: name.to_string(),
        path: archive.path.display().to_string(),
        directory_deleted: stopped::deleted_directory(&restored.stopped),
        stale_pins: Vec::new(),
        stale: false,
        checkouts,
        put_back: restored
            .put_back
            .into_iter()
            .zip(&archive.checkouts)
            .map(|(put_back, checkout)| {
                PutBackRow::restored(
                    put_back,
                    checkout.path.display().to_string(),
                    checkout.kept.wip.is_some()
                        && !lost_pins.iter().any(|pin| {
                            pin.folder == checkout.folder && pin.what == "the uncommitted work"
                        }),
                )
            })
            .filter(|row| !row.is_empty())
            .collect(),
        lost: restored.lost,
        lost_pins: lost_pins
            .into_iter()
            .map(|pin| LostPinRow {
                folder: pin.folder,
                what: pin.what,
            })
            .collect(),
        ports: port_rows(restored.ports),
        missing_mirrors,
        warnings: restored.warnings,
        planned: false,
    }))
}
