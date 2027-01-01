//! `mxv archive`, from the plan and the question to the finished archive.

use crumbkit::{Prose, Run, Yes};
use multiverse::{
    Archive, ArchiveOptions, ArchivePlanned, Archived, Archives, FinishDone, Finished, Git,
    Lifecycle, MergeTips, Mode, VolumesAsked, Workspace, WorkspaceName, Workspaces,
};

use super::asking::{must_ask, question};
use super::earlier::warn_if_moved;
use super::failure::{Asked, Given};
use super::options::{options, with_yes};
use super::outsider::{outside_reason, refuse_outsider};
use super::result::{ArchiveResult, DisposableRow, Done, dry_result, result_of, unchanged};
use super::{ArchiveArgs, ArchiveFailure, archives};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::run_failures::RunFailure;
use crate::verbs::{configured, parse_name};

/// Returns the name of the workspace that `args` names, or else of the one
/// that holds the current directory.
fn chosen(environment: &Environment, args: &ArchiveArgs) -> Result<WorkspaceName, crumbkit::Error> {
    if let Some(text) = args.named() {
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

/// How an archive of merged work ended without an error.
pub(crate) enum Ended {
    /// The archive ran, or had nothing left to do.
    Done(Box<Prose<ArchiveResult>>),
    /// The workspace stays, because it changed after the check that found it
    /// merged, as the sentence says.
    Kept(String),
}

/// Returns the end of an archive with `result`.
fn ended(result: Prose<ArchiveResult>) -> Ended {
    Ended::Done(Box::new(result))
}

/// Archives the workspace that `args` names.
pub(crate) fn archive(
    output: &mut Run,
    environment: &Environment,
    args: &ArchiveArgs,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    match archive_while_merged(output, environment, args, None, served)? {
        Ended::Done(result) => Ok(*result),
        // Only an archive with `tips` compares the workspace with them.
        Ended::Kept(_) => {
            let given = Given::archive(args, output.is_dry_run());
            Err(changed(&chosen(environment, args)?, given).into())
        }
    }
}

/// Archives the workspace that `args` names. With `tips`, which were read
/// before the check that found its change merged, it keeps a workspace that
/// no longer holds them, which the library compares under the workspace's
/// lock.
pub(crate) fn archive_while_merged(
    output: &mut Run,
    environment: &Environment,
    args: &ArchiveArgs,
    tips: Option<&MergeTips>,
    served: &mut crate::proxy::Served,
) -> Result<Ended, crumbkit::Error> {
    let name = chosen(environment, args)?;
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let runs = environment.runs()?;
    let options = options(environment, &name, args)?;
    let given = Given::archive(args, output.is_dry_run());
    let refused = Asked::new(environment, &name, given);
    if output.is_dry_run() {
        return dry_run(&workspaces, &records, &refused, args, options).map(ended);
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
            return archived_already(environment, &archive, served).map(ended);
        }
        ArchivePlanned::Refused(refusal) => return Err(refused.refused(refusal)),
        ArchivePlanned::Finish(archive) => {
            return finish_stopped(&refused, &lifecycle, &archive, served).map(ended);
        }
    };
    let workspace = plan.removal.workspace.clone();
    let running = processes::running(environment, &workspace)?;
    if running.is_empty() {
        refuse_outsider(&workspace, given)?;
    }
    let cd = cd_target(environment, &workspace.path);
    if must_ask(&plan, &running) {
        args.confirm(output, &question(&plan, &running))?;
    }
    let uncommitted = plan.uncommitted.clone();
    let mut warnings = plan.warnings.clone();
    // Under the lock, the library plans again and archives only what the
    // question named, or, when nothing was asked, only a plan that still holds
    // nothing to ask about. An archive that keeps units may stop none, so a
    // unit that runs by then makes it refuse.
    let running = if args.keeps_units {
        Vec::new()
    } else {
        running
    };
    let mut asked = VolumesAsked::new().with_units(running.clone());
    if !args.answered() {
        asked = asked.as_planned();
    }
    if let Some(tips) = tips {
        asked = asked.while_merged(tips.clone());
    }
    let earlier = plan.earlier.clone();
    let outcome = lifecycle.archive(plan, &asked);
    if let Some(earlier) = &earlier
        && !matches!(outcome, Ok(Archived::Done(_)))
    {
        warn_if_moved(&records, earlier);
    }
    let done = match outcome.map_err(MxvFailure::from)? {
        Archived::Done(done) => *done,
        Archived::Finished(done) => {
            return finished(environment, &name, *done, served).map(ended);
        }
        Archived::Unchanged(archive) => {
            return archived_already(environment, &archive, served).map(ended);
        }
        Archived::Refused(refusal) => return Err(refused.refused(refusal)),
        Archived::Changed => return Err(changed(&name, given).into()),
        Archived::ChangedSinceMerged { change, stopped } => {
            let mut reason = format!("it changed after mxv checked that it merged: {change}");
            if !stopped.is_empty() {
                let units = stopped.join(", ");
                reason.push_str(&format!(
                    "; mxv found this after it stopped the units {units}, which stay stopped"
                ));
            }
            return Ok(Ended::Kept(reason));
        }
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
    for warning in &done.removal.warnings {
        // Both plans name a linked worktree.
        if !warnings.contains(warning) {
            warnings.push(warning.clone());
        }
    }
    warnings.extend(processes::held_sentences(&name, done.finished.finish.held));
    sync_after_archive(environment, &workspace, served)?;
    let result = Done {
        stopped: running,
        disposable: DisposableRow::of(&done.disposable),
        late: done.late,
        warnings,
        cd,
        earlier: done.earlier.map(|name| name.to_string()),
    };
    Ok(ended(Prose::new(result_of(
        &done.finished.archive,
        &uncommitted,
        result,
        false,
    ))))
}

/// Returns the failure of an archive of the workspace `name` that changed
/// after the plan: a unit started, or the archive would delete, lose or warn
/// of something, which the caller did not see.
fn changed(name: &WorkspaceName, given: Given) -> ArchiveFailure {
    ArchiveFailure::WorkspaceChanged {
        given,
        name: name.to_string(),
    }
}

/// Finishes the archive `archive`, whose workspace an earlier run removed.
fn finish_stopped(
    asked: &Asked<'_>,
    lifecycle: &Lifecycle<'_, Git>,
    archive: &Archive,
    served: &mut crate::proxy::Served,
) -> Result<Prose<ArchiveResult>, crumbkit::Error> {
    let environment = asked.environment();
    match lifecycle.finish(archive).map_err(MxvFailure::from)? {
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
            let mut result = result_of(&archive, &[], done, true);
            result.would_ask = Some(false);
            return Ok(Prose::new(result));
        }
    };
    let workspace = &plan.removal.workspace;
    let running = processes::running(environment, workspace)?;
    if running.is_empty() {
        refuse_outsider(workspace, asked.given())?;
    }
    let cd = cd_target(environment, &workspace.path);
    let asks = !args.answered() && must_ask(&plan, &running);
    let mut result = dry_result(&plan, running, cd);
    result.would_ask = Some(asks);
    if args.yes == Yes::default() {
        result.with_yes = with_yes(workspaces, records, asked, &plan)?;
    }
    Ok(Prose::new(result))
}
