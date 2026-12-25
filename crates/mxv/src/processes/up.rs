//! `mxv up`, `mxv restart` and the start that both share.

use std::path::PathBuf;

use crumbkit::Run;
use multiverse::{BuildsPassed, Manifest, SyncMode, UpOutcome, Workspace, WorkspaceLock};

use super::building::{Building, Interrupted};
use super::down::stop_every;
use super::grant_question::ask_first;
use super::manifest::{required_manifest, start_warnings};
use super::started::{not_started, started};
use super::{Context, Started, context, sync_proxy};
use crate::cli::ProcessesArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::run_failures::RunFailure;

/// Returns the units that `up` starts in `workspace` when the command line
/// names `named`: `named` itself, or, when it is empty and `mxv reclaim`
/// marked the workspace, the marked units that `manifest` still declares.
/// An empty result means every unit of the manifest. When another
/// `mxv up` starts the last marked units between the question and the
/// lock, the selection under the lock becomes every unit, and the build
/// refuses with `mxv::permissions::not_granted`; nothing starts, and
/// running the command again asks again.
pub(super) fn selection(
    workspace: &Workspace,
    manifest: &Manifest,
    named: &[String],
) -> Vec<String> {
    match &workspace.reclaimed {
        // `mxv reclaim` recorded what ran, so `up` starts the same
        // processes again. A name that the manifest no longer declares is
        // left out.
        Some(reclaimed) if named.is_empty() => reclaimed
            .processes
            .iter()
            .filter(|name| manifest.unit(name).is_some())
            .cloned()
            .collect(),
        _ => named.to_vec(),
    }
}

/// Starts the units that `args` names and their dependencies, then warns of unused databases.
pub(crate) fn up(
    output: &mut Run,
    environment: &Environment,
    args: &ProcessesArgs,
    served: &mut Served,
) -> Result<Result<Started, Interrupted>, crumbkit::Error> {
    let mut context = context(environment, args.workspace.as_ref(), &args.processes)?;
    // The question names the units that `up` starts, which the reclaim
    // mark narrows when the command line names none.
    ask_first(output, &context, |manifest| {
        selection(&context.workspace, manifest, &context.processes)
    })?;
    crate::preflight::announce(environment, &context.workspace);
    let lock = context.lock_live()?;
    context.mark(&lock)?;
    let manifest = required_manifest(&context)?;
    context.processes = selection(&context.workspace, &manifest, &context.processes);
    // The warnings come first, so a long or failing build cannot hide them.
    crate::warn(&start_warnings(&context.workspace, &manifest));
    let mut building = Building::new(environment);
    let passed = match building.build(&mut context, &lock, &manifest)? {
        Ok(passed) => passed,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let started = start(&mut context, passed, &manifest, &args.processes, &["up"]);
    let rows = match building.started(started)? {
        Ok(rows) => rows,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    crate::warn(&context.runs.service_warnings(&context.workspace, &manifest));
    sync_proxy(environment, &context, SyncMode::Start, served);
    Ok(Ok(rows))
}

/// Starts the context's processes, and returns their rows or the failure
/// of the first one that does not start. A unit that lacks a required
/// secret is a failure of the batch, a unit that depends on it is a row
/// whose note says why it did not start, and every other unit starts.
/// `passed` proves that their builds passed. `named` is what the command
/// line named, which narrows the reclaim mark once they start. `command`
/// is the command that starts them, `up` or `restart`.
pub(super) fn start(
    context: &mut Context,
    passed: BuildsPassed<'_>,
    manifest: &Manifest,
    named: &[String],
    command: &'static [&'static str],
) -> Result<Started, crumbkit::Error> {
    let workspace = context.workspace.name.to_string();
    let mut earlier = Vec::new();
    let outcome = context.runs.up(
        passed,
        &context.store,
        &mut context.workspace,
        manifest,
        &context.processes,
        &mut earlier,
    );
    let messages: Vec<String> = earlier
        .iter()
        .map(|note| note.message().to_owned())
        .collect();
    crate::warn(&messages);
    match outcome.map_err(MxvFailure::from)? {
        UpOutcome::Up(statuses) => {
            context.forget_reclaim(named)?;
            Ok(started(command, context, &statuses, Vec::new()))
        }
        UpOutcome::Withheld { statuses, withheld } => {
            // The units that did not start stay in the reclaim mark.
            let ran: Vec<String> = statuses
                .iter()
                .filter(|status| !not_started(status))
                .map(|status| status.name.clone())
                .collect();
            if !ran.is_empty() {
                context.forget_reclaim(&ran)?;
            }
            Ok(started(command, context, &statuses, withheld))
        }
        UpOutcome::Left {
            unstoppable,
            not_started,
        } => Err(RunFailure::Unstoppable {
            process: unstoppable.process,
            pid: unstoppable.pid,
            unverified: unstoppable.unverified,
            not_started,
        }
        .into()),
        UpOutcome::Unrunnable(unrunnable) => Err(RunFailure::Unrunnable {
            kind: Box::new(unrunnable.kind),
            workspace,
            unit: unrunnable.unit,
            message: unrunnable.message,
        }
        .into()),
        UpOutcome::UnknownProcess(process) => {
            Err(RunFailure::UnknownProcess { workspace, process }.into())
        }
        UpOutcome::PortTaken {
            process,
            port,
            number,
            holders,
        } => Err(RunFailure::PortTaken {
            workspace,
            process,
            port,
            number,
            holders,
        }
        .into()),
        UpOutcome::Exited {
            process,
            code,
            signal,
            log,
            started_by,
        } => Err(RunFailure::Exited {
            workspace,
            process,
            code,
            signal,
            log: log.map(PathBuf::into_boxed_path),
            started_by,
        }
        .into()),
        UpOutcome::ForeignListener {
            process,
            port,
            number,
            pid,
            log,
            started_by,
            needed_by,
        } => Err(RunFailure::ForeignListener {
            workspace,
            process,
            port,
            number,
            pid,
            log: log.map(PathBuf::into_boxed_path),
            started_by,
            needed_by,
        }
        .into()),
        UpOutcome::DetachedListener {
            process,
            port,
            number,
            pid,
            log,
        } => Err(RunFailure::DetachedListener {
            workspace,
            process,
            port,
            number,
            pid,
            log: log.map(PathBuf::into_boxed_path),
        }
        .into()),
        UpOutcome::NotReady {
            process,
            waited,
            timeout,
            log,
            started_by,
            needed_by,
        } => Err(RunFailure::NotReady {
            workspace,
            process,
            waited: Box::new(waited),
            seconds: timeout.as_secs(),
            log: log.map(PathBuf::into_boxed_path),
            started_by,
            needed_by,
        }
        .into()),
    }
}

/// Stops the processes that `args` names, or every process, and starts
/// them again with their dependencies, once their builds have passed, so
/// a build that fails leaves them running.
pub(crate) fn restart(
    output: &mut Run,
    environment: &Environment,
    args: &ProcessesArgs,
    served: &mut Served,
) -> Result<Result<Started, Interrupted>, crumbkit::Error> {
    let mut context = context(environment, args.workspace.as_ref(), &args.processes)?;
    context.restart = true;
    let manifest = required_manifest(&context)?;
    if let Err(unknown) = manifest.start_order(&context.processes) {
        return Err(RunFailure::UnknownProcess {
            workspace: context.workspace.name.to_string(),
            process: unknown.into_name(),
        }
        .into());
    }
    ask_first(output, &context, |_| context.processes.clone())?;
    let lock = context.lock_live()?;
    context.mark(&lock)?;
    // The warnings come first, so a long or failing build cannot hide them.
    crate::warn(&start_warnings(&context.workspace, &manifest));
    let mut building = Building::new(environment);
    let passed = match building.build(&mut context, &lock, &manifest)? {
        Ok(passed) => passed,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let replaced = replace(&mut context, &lock, passed, &manifest, &args.processes);
    let rows = match building.started(replaced)? {
        Ok(rows) => rows,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    sync_proxy(environment, &context, SyncMode::Start, served);
    Ok(Ok(rows))
}

/// Stops the context's processes and starts them again. It is the only
/// path that stops and then starts, and it takes `passed`, so a restart
/// cannot stop a process before the builds have passed.
fn replace(
    context: &mut Context,
    lock: &WorkspaceLock,
    passed: BuildsPassed<'_>,
    manifest: &Manifest,
    named: &[String],
) -> Result<Started, crumbkit::Error> {
    stop_every(context, lock, Some(manifest))?;
    start(context, passed, manifest, named, &["restart"])
}
