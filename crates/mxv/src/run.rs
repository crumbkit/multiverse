//! `mxv run`, which runs a task of a workspace through deadband and passes
//! its exit code on, or lists the tasks when it names none.
//!
//! A task is declared in a manifest, or is a mise task of a checkout, which
//! [`TaskRef`] tells apart. The lookup reads every manifest and asks mise
//! about every checkout before anything runs, so a failure of the lookup
//! leaves nothing running.

use std::path::PathBuf;
use std::process::ExitCode;

use crumbkit::{Document, Row, Run, Sink};
use multiverse::{CommandEnd, TaskEnd, TaskServices, printable};
use multiverse::{Store, TaskStart};
use schemars::JsonSchema;
use serde::Serialize;

use crate::admission::Deadband;
use crate::cli::RunArgs;
use crate::environment::Environment;
use crate::exec::{ExecFailure, agent_marker, finish};
use crate::failures::MxvFailure;
use crate::processes::{self, Context};
use crate::run_failures::RunFailure;
use crate::signals::Kind;

mod failure;
mod resolve;
#[cfg(test)]
mod tests;

pub(crate) use failure::{SharedTask, TaskFailure};
pub(crate) use resolve::narrowed;
use resolve::{Found, Home, TaskRef, homes, resolve};

/// The document that `mxv run` prints when it names no task.
pub(crate) const RUN: Document<Vec<TaskRow>> = Document::new(
    "mxv",
    "run",
    1,
    "Each task of the workspace: those that a manifest declares, then those that mise lists, by checkout.",
)
.when_empty("the workspace's manifests declare no task, and mise lists none");

/// Why `--fields` is refused for a task.
const TEXT_ONLY: &str = "mxv run hands the terminal to the task";

/// One task of a workspace, as `mxv run` lists it.
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq, Row)]
pub(crate) struct TaskRow {
    /// The name that `mxv run` takes.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    name: String,
    /// Where the task comes from: `mxv.toml` or `mise`.
    #[row(column)]
    source: String,
    /// The folder of the checkout that holds it, or null for the workspace
    /// manifest of a workspace with several checkouts.
    #[row(column)]
    checkout: Option<String>,
    /// Whether it takes a place from deadband.
    #[row(column)]
    gate: bool,
}

/// Returns what starts the task `found` with `args`, and whether it takes
/// a place from deadband.
fn start_of(found: &Found<'_>, args: &[String]) -> (TaskStart, bool) {
    let root: PathBuf = found.home.tasks.root.clone();
    let (start, gate) = match &found.reference {
        TaskRef::Mise(name) => (TaskStart::mise(root, name, args), true),
        TaskRef::Declared(_, task) => {
            let mut argv = task.argv.words().to_vec();
            argv.extend_from_slice(args);
            (
                TaskStart::new(
                    root,
                    task.dir.clone(),
                    argv,
                    TaskServices::Needs(task.needs.clone()),
                ),
                task.gate,
            )
        }
    };
    (
        start.with_own_ports(found.home.tasks.own_ports.clone()),
        gate,
    )
}

/// Lists the tasks of the workspace that `args` names.
fn list(environment: &Environment, args: &RunArgs) -> Result<Vec<TaskRow>, crumbkit::Error> {
    let context = processes::context(environment, args.workspace.as_ref(), &[])?;
    processes::refuse_unfinished(&context.workspace, context.runs.mirrors())?;
    let homes = homes(&context, args.repo.as_ref())?;
    Ok(homes.iter().flat_map(Home::rows).collect())
}

/// Runs the task `name` that `args` names. It returns how the task
/// ended and whether mxv caught a signal while it ran.
fn run_task(
    output: &Run,
    environment: &Environment,
    args: &RunArgs,
    name: &str,
) -> Result<(CommandEnd, bool), crumbkit::Error> {
    let mut context = processes::context(environment, args.workspace.as_ref(), &[])?;
    processes::refuse_unfinished(&context.workspace, context.runs.mirrors())?;
    let workspace = context.workspace.name.to_string();
    let homes = homes(&context, args.repo.as_ref())?;
    let found = resolve(&workspace, &homes, name, args.task_words())?;
    if output.is_json() {
        return Err(TaskFailure::JsonRefused.into());
    }
    crate::warn(&found.note.iter().cloned().collect::<Vec<_>>());
    let (start, gate) = start_of(&found, args.task_words());
    match run_start(&mut context, environment, start, gate, Kind::Task)? {
        (TaskEnd::Exited(end), caught) => Ok((end, caught)),
        (TaskEnd::Unstartable { reason }, _) => Err(ExecFailure::Unstartable {
            workspace,
            process: name.to_owned(),
            reason,
        }
        .into()),
    }
}

/// Gives the workspace of `context` its ports, runs `start` on the host,
/// through deadband when `gate` is true, and returns how it ended and
/// whether a signal reached mxv while it ran. `kind` says which signals to
/// mxv cancel it: a `SIGTERM` cancels a task of `mxv run` and a command of
/// `mxv exec` alike, and when phase runs it in a process group of its own,
/// because it has no terminal, `SIGINT`, `SIGHUP` and `SIGQUIT` cancel it
/// too.
pub(crate) fn run_start(
    context: &mut Context,
    environment: &Environment,
    start: TaskStart,
    gate: bool,
    kind: Kind,
) -> Result<(TaskEnd, bool), crumbkit::Error> {
    // The lock covers the ports and the plan. It ends before the task
    // starts, so a long test run never stops `up` or `down`.
    let lock = context.lock_live()?;
    context.mark(&lock)?;
    let manifest = context
        .workspace
        .manifest()
        .map_err(RunFailure::manifest_of(&context.workspace))?
        .unwrap_or_default();
    let store = Store::new(environment.records()?);
    let runs = &context.runs;
    let record = &mut context.workspace;
    let prepared = runs
        .prepare_task(&lock, &store, record, &manifest, start)
        .map_err(MxvFailure::from)?;
    drop(lock);
    let prepared = prepared.map_err(|unrunnable| RunFailure::Unrunnable {
        kind: Box::new(unrunnable.kind),
        workspace: record.name.to_string(),
        unit: unrunnable.unit,
        message: unrunnable.message,
    })?;
    // The plan's notes, such as each provided variable that it left unset,
    // go on standard error before the task starts, so they come before
    // anything the task prints.
    crate::say(
        &prepared
            .notes()
            .iter()
            .flat_map(|(unit, notes)| {
                notes
                    .iter()
                    .map(move |note| info_line(unit, note.message()))
            })
            .collect::<Vec<_>>(),
    );
    // A person who runs a task in a workspace is using it, so mxv touches
    // it while the task runs.
    let _toucher = runs.keep_touched(&record.name, processes::TOUCH_EVERY);
    let terminal = crate::stdin_is_terminal() && crate::stdout_is_terminal();
    let kind = kind.in_own_group(multiverse::phase::exec_runs_in_own_group(terminal));
    let mut admission = Deadband::for_task(environment, gate, kind);
    let ended = prepared
        .run(&mut admission, terminal, agent_marker())
        .map_err(MxvFailure::from)?;
    Ok((ended, admission.heard()))
}

/// Returns the line of standard error that prints `note`, a note of the
/// plan about the unit `unit`, with each control and format character of
/// both escaped.
fn info_line(unit: &str, note: &str) -> String {
    format!("info: {}: {}", printable(unit), printable(note))
}

/// Runs the task that `args` names and returns its exit code, or prints
/// the workspace's tasks when `args` names none.
pub(crate) fn run(mut output: Run, environment: &Environment, args: &RunArgs) -> ExitCode {
    let Some(name) = args.task() else {
        return crumbkit::finish(output, RUN, list(environment, args));
    };
    let mut sink = Sink::standard();
    if let Some(code) = output.refuse_fields_for_text(&mut sink, TEXT_ONLY) {
        return code;
    }
    match run_task(&output, environment, args, name) {
        Ok((end, caught)) => finish("task", end, caught),
        Err(error) => output.fail(&mut sink, error.failure()),
    }
}
