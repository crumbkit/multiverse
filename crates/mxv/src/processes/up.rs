//! `mxv up`, `mxv restart` and the start that both share.

use std::path::PathBuf;

use crumbkit::Run;
use multiverse::{
    BuildsPassed, Manifest, ProcessStatus, SecretFailure, SyncMode, UNLOCK_WAIT, UpOutcome,
    Workspace, WorkspaceLock,
};

use super::building::{Building, Built, Interrupted};
use super::down::stop_every;
use super::ending::end;
use super::grant_question::ask_first;
use super::manifest::{required_manifest, start_warnings};
use super::started::{Starter, not_started, started};
use super::{Context, Started, context, sync_proxy};
use crate::cli::StartArgs;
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

/// The rows that a start prints, and the units that it left out.
#[derive(Debug)]
pub(super) struct Rows {
    /// The rows and failures of the document.
    batch: Started,
    /// Each unit that lacks a secret, or that depends on one that does.
    left_out: Vec<String>,
}

impl Rows {
    /// Returns the rows of `statuses` and the failures of `withheld` for the
    /// command `command` in the workspace of `context`.
    fn new(
        command: &'static [&'static str],
        context: &Context,
        statuses: &[ProcessStatus],
        withheld: Vec<SecretFailure>,
    ) -> Self {
        let lacking = withheld.iter().map(|failure| failure.consumer.to_string());
        let blocked = statuses.iter().filter(|status| not_started(status));
        let left_out = lacking.chain(blocked.map(|status| status.name.clone()));
        Self {
            left_out: left_out.collect(),
            batch: started(command, context, statuses, withheld),
        }
    }

    /// Returns the rows of a command whose every named unit is refused, and
    /// says on standard error that nothing builds or starts. `reclaimed` says
    /// that the command named none, and its units are those that `mxv reclaim`
    /// stopped.
    fn refused(
        command: &'static [&'static str],
        context: &Context,
        (statuses, withheld): (&[ProcessStatus], Vec<SecretFailure>),
        reclaimed: bool,
    ) -> Self {
        crate::notice(if reclaimed {
            "every unit that `mxv reclaim` stopped is refused, so mxv builds and starts nothing"
        } else if context.restart {
            "every unit that the command names is refused, so mxv builds, stops and starts nothing"
        } else {
            "every unit that the command names is refused, so mxv builds and starts nothing"
        });
        Self::new(command, context, statuses, withheld)
    }

    /// Leaves the last line of the command in `served` when a unit was left
    /// out, and returns the document's rows.
    fn ended(self, context: &Context, served: &mut Served) -> Started {
        end(context, &self.left_out, served);
        self.batch
    }
}

/// Gives a person at the terminal [`UNLOCK_WAIT`] to unlock 1Password, once for
/// the whole command. Without one, such as when a coding agent runs mxv or with
/// `--no-input`, the units together wait as long as one unit's secrets may take.
pub(crate) fn wait_for_person(output: &Run, context: &mut Context) {
    if !output.no_input() && crate::person_can_answer() {
        context.runs = context.runs.clone().with_unlock_wait(UNLOCK_WAIT);
    }
}

/// Starts the units that `args` names and their dependencies, then warns of unused databases.
pub(crate) fn up(
    output: &mut Run,
    environment: &Environment,
    args: &StartArgs,
    served: &mut Served,
) -> Result<Result<Started, Interrupted>, crumbkit::Error> {
    let mut context = context(environment, args.on.workspace.as_ref(), &args.on.processes)?;
    context.now = args.now;
    wait_for_person(output, &mut context);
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
    let mut building = Building::new(environment, &context);
    let passed = match building.build(&mut context, &lock, &manifest)? {
        Ok(Built::Passed(passed)) => passed,
        Ok(Built::Refused { statuses, withheld }) => {
            let refused = (&statuses[..], withheld);
            let rows = Rows::refused(&["up"], &context, refused, args.on.processes.is_empty());
            return Ok(Ok(rows.ended(&context, served)));
        }
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let started = start(
        &mut context,
        passed,
        &manifest,
        &args.on.processes,
        Starter::Up,
    );
    let rows = match building.started(started)? {
        Ok(rows) => rows,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    crate::warn(&context.runs.service_warnings(&context.workspace, &manifest));
    sync_proxy(environment, &context, SyncMode::Start, served);
    Ok(Ok(rows.ended(&context, served)))
}

/// Starts the context's processes, and returns their rows or the failure
/// of the first one that does not start. A unit that lacks a required
/// secret is a failure of the batch, a unit that depends on it is a row
/// whose note says why it did not start, and every other unit starts.
/// `passed` proves that their builds passed. `named` is what the command
/// line named, which narrows the reclaim mark once they start. `by` is the
/// command that starts them.
pub(super) fn start(
    context: &mut Context,
    passed: BuildsPassed<'_>,
    manifest: &Manifest,
    named: &[String],
    by: Starter,
) -> Result<Rows, crumbkit::Error> {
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
    by.keep_own(&mut earlier);
    let messages: Vec<String> = earlier
        .iter()
        .map(|note| note.message().to_owned())
        .collect();
    crate::warn(&messages);
    match outcome.map_err(MxvFailure::from)? {
        UpOutcome::Up(mut statuses) => {
            by.keep_own_of(&mut statuses);
            context.forget_reclaim(named)?;
            Ok(Rows::new(by.command(), context, &statuses, Vec::new()))
        }
        UpOutcome::Withheld {
            mut statuses,
            withheld,
        } => {
            by.keep_own_of(&mut statuses);
            // The units that did not start stay in the reclaim mark.
            let ran: Vec<String> = statuses
                .iter()
                .filter(|status| !not_started(status))
                .map(|status| status.name.clone())
                .collect();
            if !ran.is_empty() {
                context.forget_reclaim(&ran)?;
            }
            Ok(Rows::new(by.command(), context, &statuses, withheld))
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
        UpOutcome::Unrunnable(unrunnable) => {
            Err(RunFailure::unrunnable_start(workspace, unrunnable, context.now).into())
        }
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
/// them again with their dependencies, once their secrets are read and their
/// builds have passed, so a build that fails leaves them running. A unit whose
/// secret cannot be read keeps running, and the others restart.
pub(crate) fn restart(
    output: &mut Run,
    environment: &Environment,
    args: &StartArgs,
    served: &mut Served,
) -> Result<Result<Started, Interrupted>, crumbkit::Error> {
    let mut context = context(environment, args.on.workspace.as_ref(), &args.on.processes)?;
    context.now = args.now;
    context.restart = true;
    wait_for_person(output, &mut context);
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
    let mut building = Building::new(environment, &context);
    let passed = match building.build(&mut context, &lock, &manifest)? {
        Ok(Built::Passed(passed)) => passed,
        Ok(Built::Refused { statuses, withheld }) => {
            let refused = (&statuses[..], withheld);
            let rows = Rows::refused(&["restart"], &context, refused, false);
            return Ok(Ok(rows.ended(&context, served)));
        }
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let replaced = replace(&mut context, &lock, passed, &manifest, &args.on.processes);
    let rows = match building.started(replaced)? {
        Ok(rows) => rows,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    sync_proxy(environment, &context, SyncMode::Start, served);
    Ok(Ok(rows.ended(&context, served)))
}

/// Stops the context's processes and starts them again, but for those that
/// lack a secret, which keep running. It is the only
/// path that stops and then starts, and it takes `passed`, so a restart
/// cannot stop a process before its secrets are read and the builds have
/// passed.
fn replace(
    context: &mut Context,
    lock: &WorkspaceLock,
    passed: BuildsPassed<'_>,
    manifest: &Manifest,
    named: &[String],
) -> Result<Rows, crumbkit::Error> {
    let stopping = context
        .runs
        .stopped_by_restart(&passed, &context.workspace, manifest, &context.processes)
        .map_err(MxvFailure::from)?;
    // No name means every unit to `down`, so a restart that keeps each unit
    // running stops none.
    match stopping {
        None => stop_every(context, lock, Some(manifest), &[])?,
        Some(names) if names.is_empty() => {}
        Some(names) => stop_every(context, lock, Some(manifest), &names)?,
    }
    start(context, passed, manifest, named, Starter::Restart)
}
