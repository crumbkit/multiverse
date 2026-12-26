//! `mxv archive`, from the plan and the question to the finished archive.

use crumbkit::{Prose, Run, Yes};
use multiverse::{
    Archive, ArchiveOptions, ArchivePlan, ArchivePlanned, Archived, Archives, FinishDone, Finished,
    Git, Lifecycle, Mode, VolumesAsked, Workspace, WorkspaceName, Workspaces, in_quotes, printable,
};

use super::earlier::warn_if_moved;
use super::failure::{Asked, Given};
use super::options::{options, with_yes};
use super::outsider::{outside_reason, refuse_outsider};
use super::result::{
    ArchiveResult, DisposableRow, Done, IgnoredRow, dry_result, result_of, unchanged,
};
use super::{ArchiveArgs, ArchiveFailure, and_list, archives, counted, volumes_clause};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::question::ending::{a_yes, declared_paths};
use crate::run_failures::RunFailure;
use crate::verbs::{configured, parse_name};

/// Returns the name of the workspace that `args` names, or else of the one
/// that holds the current directory.
fn chosen(environment: &Environment, args: &ArchiveArgs) -> Result<WorkspaceName, crumbkit::Error> {
    if let Some(text) = &args.workspace {
        return Ok(parse_name(text)?);
    }
    let store = multiverse::Store::new(environment.records()?);
    match processes::current(&store, environment)? {
        Some(workspace) => Ok(workspace.name),
        None => Err(RunFailure::NotCurrent.into()),
    }
}

/// Returns the directory to change to after an archive of a workspace at
/// `path`, when the current directory is inside it.
fn cd_target(environment: &Environment, path: &std::path::Path) -> Option<String> {
    let current = environment.current_dir()?;
    let current = current
        .canonicalize()
        .unwrap_or_else(|_| current.to_path_buf());
    let inside = current.starts_with(path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
    inside.then(|| path.parent().unwrap_or(path).display().to_string())
}

/// Returns the question that an archive of `plan` asks.
fn question(plan: &ArchivePlan, running: &[String], volumes: &[String]) -> String {
    let workspace = &plan.removal.workspace;
    let mut text = format!(
        "Archive the workspace {}? It keeps each checkout's commit in a pin and deletes {}.",
        workspace.name,
        crate::question::seen(&workspace.path)
    );
    if !running.is_empty() {
        text.push_str(&format!(" It stops {}.", running.join(", ")));
    }
    if !plan.removal.manifest.is_empty() {
        text.push_str(&format!(
            " It deletes {}, which only the repository's mxv.toml declares disposable.",
            crate::question::listed(&plan.removal.manifest)
        ));
    }
    let uncommitted: Vec<String> = plan
        .uncommitted
        .iter()
        .filter(|work| !work.changes.is_empty())
        .map(|work| in_quotes(&work.folder))
        .collect();
    if !uncommitted.is_empty() {
        text.push_str(&format!(
            " It keeps the uncommitted work of {} on pins, without a commit on any branch, and restore puts it back uncommitted.",
            uncommitted.join(", ")
        ));
    }
    let ignored = IgnoredRow::planned(plan);
    if !ignored.is_empty() {
        let count: usize = ignored.iter().map(|row| row.paths.len()).sum();
        let folders: Vec<String> = ignored.iter().map(|row| in_quotes(&row.folder)).collect();
        text.push_str(&format!(
            " It keeps {} of {} in a private file that only you can read, and restore writes them back.",
            counted(count, "ignored file", "ignored files"),
            and_list(&folders)
        ));
    }
    if !plan.lost.is_empty() {
        text.push_str(&format!(
            " It loses {}.",
            crate::question::listed(&plan.lost)
        ));
    }
    for warning in &plan.warnings {
        text.push_str(&format!(" Warning: {}.", printable(warning)));
    }
    text.push_str(&volumes_clause(volumes));
    let paths = declared_paths(plan.removal.manifest.len())
        .map_or_else(String::new, |paths| format!(" and deletes {paths}"));
    let does = format!("archives the workspace {}{paths}", workspace.name);
    format!("{text}\n{}", a_yes(&[does], "Archive it?"))
}

/// Returns the question of the finish of the archive of the workspace
/// `name`, which deletes the docker volumes `volumes`.
pub(super) fn finish_question(name: &WorkspaceName, volumes: &[String]) -> String {
    format!("Finish the archive of {name}?{}", volumes_clause(volumes))
}

/// Archives the workspace that `args` names.
pub(crate) fn archive(
    output: &mut Run,
    environment: &Environment,
    args: &ArchiveArgs,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    let name = chosen(environment, args)?;
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let runs = environment.runs()?;
    let options = options(environment, &name, args)?;
    let given = Given::archive(args, output.is_dry_run());
    let refused = Asked::new(environment, &name, given);
    if output.is_dry_run() {
        return dry_run(&workspaces, &records, &refused, args, options);
    }
    let lifecycle = Lifecycle::new(&workspaces, &records, &runs).with_in_use(outside_reason);
    // The plan holds the workspace's lock while it plans, and no lock is
    // held while the question is open.
    let planned = lifecycle
        .plan_archive(&name, options)
        .map_err(MxvFailure::from)?;
    let plan = match planned {
        ArchivePlanned::Ready(plan) => *plan,
        ArchivePlanned::Unchanged(archive) => {
            return archived_already(environment, &archive, served);
        }
        ArchivePlanned::Refused(refusal) => return Err(refused.refused(refusal)),
        ArchivePlanned::Finish(archive) => {
            return finish_stopped(output, &refused, args, &lifecycle, &archive, served);
        }
    };
    let workspace = plan.removal.workspace.clone();
    let running = processes::running(environment, &workspace)?;
    if running.is_empty() {
        refuse_outsider(&workspace, given)?;
    }
    let cd = cd_target(environment, &workspace.path);
    let volumes = if args.delete_volumes {
        processes::volumes(environment, &workspace)?.names()
    } else {
        Vec::new()
    };
    args.confirm(output, &question(&plan, &running, &volumes))?;
    let uncommitted = plan.uncommitted.clone();
    let mut warnings = plan.warnings.clone();
    // Under the lock, the library plans again and archives only what the
    // question named. An archive that keeps units may stop none, so a unit
    // that runs by then makes it refuse.
    let running = if args.keeps_units {
        Vec::new()
    } else {
        running
    };
    let asked = VolumesAsked::new(volumes).with_units(running.clone());
    let earlier = plan.earlier.clone();
    let outcome = lifecycle.archive(plan, &asked);
    if let Some(earlier) = &earlier
        && !matches!(outcome, Ok(Archived::Done(_)))
    {
        warn_if_moved(&records, earlier);
    }
    let done = match outcome.map_err(MxvFailure::from)? {
        Archived::Done(done) => *done,
        Archived::Finished(done) => return finished(environment, &name, *done, served),
        Archived::Unchanged(archive) => return archived_already(environment, &archive, served),
        Archived::Refused(refusal) => return Err(refused.refused(refusal)),
        Archived::Changed => return Err(changed(&name, given).into()),
        Archived::InUse(reason) => {
            return Err(ArchiveFailure::InUse {
                name: name.to_string(),
                reason,
                given,
            }
            .into());
        }
        Archived::Unstoppable(unstoppable) => {
            return Err(RunFailure::Unstoppable {
                process: unstoppable.process,
                pid: unstoppable.pid,
                unverified: unstoppable.unverified,
                not_started: Vec::new(),
            }
            .into());
        }
    };
    warnings.extend(done.removal.warnings.iter().cloned());
    warnings.extend(processes::held_sentences(&name, done.finished.finish.held));
    sync_after_archive(environment, &workspace, served)?;
    let result = Done {
        stopped: running,
        disposable: DisposableRow::of(&done.disposable),
        late: done.late,
        volumes: done.finished.finish.volumes,
        warnings,
        cd,
        earlier: done.earlier.map(|name| name.to_string()),
    };
    Ok(Prose::new(result_of(
        &done.finished.archive,
        &uncommitted,
        result,
        false,
    )))
}

/// Returns the failure of an archive of the workspace `name` that changed
/// after the question: a unit started, or docker gained a volume, which the
/// question did not name.
fn changed(name: &WorkspaceName, given: Given) -> ArchiveFailure {
    ArchiveFailure::WorkspaceChanged {
        given,
        name: name.to_string(),
    }
}

/// Finishes the archive `archive`, whose workspace an earlier run removed.
/// With `--delete-volumes` and docker volumes of the archive, it asks first
/// and names the volumes, and otherwise it asks nothing, because it deletes
/// nothing that a person made.
fn finish_stopped(
    output: &mut Run,
    asked: &Asked<'_>,
    args: &ArchiveArgs,
    lifecycle: &Lifecycle<'_, Git>,
    archive: &Archive,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    let environment = asked.environment();
    let volumes = stale_volumes(environment, archive, args.delete_volumes)?;
    if !volumes.is_empty() {
        args.confirm(output, &finish_question(&archive.name, &volumes))?;
    }
    match lifecycle
        .finish(archive, &VolumesAsked::new(volumes))
        .map_err(MxvFailure::from)?
    {
        Finished::Done(done) => finished(environment, &archive.name, *done, served),
        Finished::Unchanged(archive) => archived_already(environment, &archive, served),
        Finished::Changed => Err(changed(&archive.name, asked.given()).into()),
        Finished::Refused(refusal) => Err(asked.refused(refusal)),
    }
}

/// Returns the result of the finish of an archive that an earlier run
/// retired, which `done` describes.
fn finished(
    environment: &Environment,
    name: &WorkspaceName,
    done: FinishDone,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    let FinishDone { archive, finish } = done;
    let result = Done {
        cd: cd_target(environment, &archive.path),
        volumes: finish.volumes,
        warnings: processes::held_sentences(name, finish.held),
        ..Done::default()
    };
    sync_after_archive(environment, &archive.workspace(), served)?;
    Ok(Prose::new(result_of(&archive, &[], result, false)))
}

/// Returns the result of an archive that finds `archive` already
/// archived. An earlier run may have stopped after it finished the archive
/// and before it synced the proxy, so the proxy, when it runs, loses the
/// routes of the archived workspace here too.
fn archived_already(
    environment: &Environment,
    archive: &Archive,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    sync_after_archive(environment, &archive.workspace(), served)?;
    Ok(Prose::new(unchanged(archive, false)))
}

/// Takes the routes of the archived `workspace` away from the proxy when
/// it runs. The workspace's record is gone, so its routes leave with it.
fn sync_after_archive(
    environment: &Environment,
    workspace: &Workspace,
    served: &mut crate::proxy::Served,
) -> Result<(), crumbkit::Error> {
    crate::proxy::sync(
        environment,
        &multiverse::Store::new(environment.records()?),
        workspace,
        multiverse::SyncMode::IfRunning,
        served,
    );
    Ok(())
}

/// Returns what the archive of the workspace of `asked` would do, and changes
/// nothing, so it takes no lock.
fn dry_run(
    workspaces: &Workspaces<Git>,
    records: &Archives,
    asked: &Asked<'_>,
    args: &ArchiveArgs,
    options: ArchiveOptions,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    let environment = asked.environment();
    let plan = match workspaces
        .plan_archive(records, asked.name(), options, Mode::DryRun)
        .map_err(MxvFailure::from)?
    {
        ArchivePlanned::Ready(plan) => *plan,
        ArchivePlanned::Unchanged(archive) => return Ok(Prose::new(unchanged(&archive, true))),
        ArchivePlanned::Refused(refusal) => return Err(asked.refused(refusal)),
        ArchivePlanned::Finish(archive) => {
            let done = Done {
                cd: cd_target(environment, &archive.path),
                ..Done::default()
            };
            return Ok(Prose::new(result_of(&archive, &[], done, true)));
        }
    };
    let workspace = &plan.removal.workspace;
    let running = processes::running(environment, workspace)?;
    if running.is_empty() {
        refuse_outsider(workspace, asked.given())?;
    }
    let cd = cd_target(environment, &workspace.path);
    let mut result = dry_result(&plan, running, cd);
    if args.yes == Yes::default() {
        result.with_yes = with_yes(workspaces, records, asked, &plan)?;
    }
    Ok(Prose::new(result))
}

/// Returns the names of the docker volumes of an archive that an earlier
/// run stopped before it deleted them, when the person asks again.
fn stale_volumes(
    environment: &Environment,
    archive: &Archive,
    delete: bool,
) -> Result<Vec<String>, crumbkit::Error> {
    match (&archive.workspace_id, delete && archive.containers_ran) {
        (Some(id), true) => Ok(environment
            .runs()?
            .archived_volumes(id)
            .map_err(MxvFailure::from)?
            .names()),
        _ => Ok(Vec::new()),
    }
}
