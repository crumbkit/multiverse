//! `mxv down`, and the stops that `mxv restart` and `mxv reclaim` make.

use crumbkit::Batch;
use multiverse::{
    Approvals, DownOutcome, DownResult, Error, Manifest, Needed, Reclaimed, Store, SyncMode,
    Workspace, WorkspaceLock, WorkspaceState,
};

use super::manifest::lenient_manifest;
use super::{Context, context, sync_proxy};
use crate::calls;
use crate::cli::ProcessesArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::rows::ProcessRow;
use crate::run_failures::RunFailure;

/// Stops the processes `names`, or every one when it is empty, and returns one result for each, in
/// the order they stopped. `needed` says whether a named unit that a
/// running unit outside the stopped set needs is kept.
fn stop(
    context: &Context,
    lock: &WorkspaceLock,
    manifest: Option<&Manifest>,
    names: &[String],
    needed: Needed,
) -> Result<Vec<DownResult>, crumbkit::Error> {
    let outcome = context
        .runs
        .down(lock, &context.workspace, manifest, names, needed)
        .map_err(MxvFailure::from)?;
    match outcome {
        DownOutcome::Down(results) => Ok(results),
        DownOutcome::UnknownProcess(process) => Err(RunFailure::UnknownProcess {
            workspace: context.workspace.name.to_string(),
            process,
        }
        .into()),
    }
}

/// Stops the processes `names`, or every one when it is empty, whether or not
/// running units need them, and fails with the first process group that outlived SIGKILL.
pub(super) fn stop_every(
    context: &Context,
    lock: &WorkspaceLock,
    manifest: Option<&Manifest>,
    names: &[String],
) -> Result<(), crumbkit::Error> {
    for result in stop(context, lock, manifest, names, Needed::Stop)? {
        if let DownResult::Unstoppable(unstoppable) = result {
            return Err(RunFailure::Unstoppable {
                process: unstoppable.process,
                pid: unstoppable.pid,
                unverified: unstoppable.unverified,
                not_started: Vec::new(),
            }
            .into());
        }
    }
    Ok(())
}

/// Stops the processes that `args` names, or every process, and returns
/// one row or failure for each. A named unit that a running unit outside
/// the named ones depends on keeps running, and its failure names the
/// units that need it.
pub(crate) fn down(
    environment: &Environment,
    args: &ProcessesArgs,
    served: &mut Served,
) -> Result<Batch<ProcessRow, RunFailure>, crumbkit::Error> {
    let mut context = context(environment, args.workspace.as_ref(), &args.processes)?;
    let lock = context.lock()?;
    let manifest = lenient_manifest(&context.workspace);
    let results = stop(
        &context,
        &lock,
        manifest.as_ref(),
        &context.processes,
        Needed::Keep,
    )?;
    // A kept unit still runs, so it stays in the reclaim mark.
    if args.processes.is_empty() {
        context.forget_reclaim(&[])?;
    } else {
        let stopped: Vec<String> = results
            .iter()
            .filter_map(|result| match result {
                DownResult::Stopped(status) => Some(status.name.clone()),
                DownResult::Unstoppable(unstoppable) => Some(unstoppable.process.clone()),
                DownResult::StillNeeded(_) => None,
            })
            .collect();
        if !stopped.is_empty() {
            context.forget_reclaim(&stopped)?;
        }
    }
    sync_proxy(environment, &context, SyncMode::IfRunning, served);
    let workspace = context.workspace.name.to_string();
    let keys: Vec<&str> = results
        .iter()
        .map(|result| match result {
            DownResult::Stopped(status) => status.name.as_str(),
            DownResult::Unstoppable(unstoppable) => unstoppable.process.as_str(),
            DownResult::StillNeeded(still) => still.unit.as_str(),
        })
        .collect();
    let mut batch = Batch::new(&["down"], "processes", &keys);
    for result in &results {
        batch.push(match result {
            DownResult::Stopped(status) => Ok(ProcessRow::from(status)),
            DownResult::Unstoppable(unstoppable) => Err(RunFailure::Unstoppable {
                process: unstoppable.process.clone(),
                pid: unstoppable.pid,
                unverified: unstoppable.unverified,
                not_started: Vec::new(),
            }),
            DownResult::StillNeeded(still) => Err(RunFailure::StillNeeded {
                workspace: workspace.clone(),
                unit: still.unit.clone(),
                by: still.by.clone(),
                unknown: still.unknown.clone(),
            }),
        });
    }
    Ok(batch)
}

/// Marks `workspace` with the processes and containers that run, and
/// then stops each of them through the stop of `mxv down`, for `mxv
/// reclaim`. When the stop fails, or mxv dies during it, the mark stays
/// and names what ran, so `mxv up` without names starts that set again.
/// It holds the workspace's lock, reads the record again and the names of
/// what still runs, and passes both to `check`, which returns why the
/// workspace is no longer idle, or `None`. When `check` gives a reason,
/// another mxv command holds the lock, the record was deleted or another
/// workspace took the name while it waited for the lock, or the record says that `mxv new` did not finish
/// the workspace, it stops nothing and returns the reason.
pub(crate) fn reclaim_stop(
    environment: &Environment,
    workspace: &Workspace,
    check: impl FnOnce(&Workspace, &[String]) -> Result<Option<String>, crumbkit::Error>,
) -> Result<Result<(), String>, crumbkit::Error> {
    let mut context = Context {
        store: Store::new(environment.records()?),
        runs: environment.runs()?,
        workspace: workspace.clone(),
        processes: Vec::new(),
        restart: false,
        now: false,
        text: false,
        failed: None,
        approvals: Approvals::none(),
    };
    let lock = match context.lock() {
        Ok(lock) => lock,
        Err(MxvFailure::Library(Error::Busy { .. })) => {
            return Ok(Err(
                "another mxv command holds the workspace's lock".to_owned()
            ));
        }
        Err(MxvFailure::NotFound { .. }) => {
            return Ok(Err(
                "the workspace's record was deleted while mxv waited for its lock".to_owned(),
            ));
        }
        Err(MxvFailure::Replaced { .. }) => {
            return Ok(Err(
                "another workspace took the name while mxv waited for its lock".to_owned(),
            ));
        }
        Err(failure) => return Err(failure.into()),
    };
    if context.workspace.state() == WorkspaceState::Creating {
        return Ok(Err(format!(
            "mxv new did not finish the workspace; {} removes it",
            calls::ticked(&calls::remove(workspace.name.as_str()))
        )));
    }
    let running = context
        .runs
        .running(&context.workspace)
        .map_err(MxvFailure::from)?;
    if let Some(reason) = check(&context.workspace, &running)? {
        return Ok(Err(reason));
    }
    // The mark goes first, so a stop that fails or a death during it
    // leaves the mark naming what ran, and `mxv up` starts that set again.
    context.workspace.reclaimed = Some(Reclaimed::new(running));
    context
        .store
        .update(&mut context.workspace)
        .map_err(MxvFailure::from)?;
    let manifest = lenient_manifest(&context.workspace);
    stop_every(&context, &lock, manifest.as_ref(), &[])?;
    Ok(Ok(()))
}
