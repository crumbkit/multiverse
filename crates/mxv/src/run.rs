//! `mxv run`, which runs a task of a workspace through deadband and passes
//! its exit code on, or lists the tasks when it names none.
//!
//! A task is declared in a manifest, or is a mise task of a checkout, which
//! [`TaskRef`] tells apart. The lookup reads every manifest and asks mise
//! about every checkout before anything runs, so a failure of the lookup
//! leaves nothing running. When a service whose variables the task receives
//! is stopped, mxv starts the workspace's services and waits for them, as
//! `processes::services` says, and then runs the task. The secrets that a
//! declared task lists are approved and read before that, as the `secrets`
//! module says.

use std::path::PathBuf;
use std::process::ExitCode;

use crumbkit::{Document, Row, Run, Sink};
use multiverse::{CommandEnd, TaskEnd, TaskSecrets, TaskServices, TaskStart, Workspace};
use schemars::JsonSchema;
use serde::Serialize;

use crate::admission::Gate;
use crate::cli::RunArgs;
use crate::environment::Environment;
use crate::exec::{ExecFailure, finish};
use crate::processes::{self, Interrupted};
use crate::run_failures::{RunFailure, TaskCall};
use crate::signals::Kind;

mod failure;
mod ready;
mod resolve;
mod secrets;
#[cfg(test)]
mod tests;

pub(crate) use failure::{SharedTask, TaskFailure};
pub(crate) use ready::Ready;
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

/// Returns the secrets that the task `found` of `workspace` lists, or `None`
/// when it lists none, as every mise task.
fn secrets_of(
    workspace: &Workspace,
    found: &Found<'_>,
) -> Result<Option<TaskSecrets>, crumbkit::Error> {
    let TaskRef::Declared(name, task) = &found.reference else {
        return Ok(None);
    };
    let secrets = TaskSecrets::of(workspace, &found.home.tasks, name, task);
    Ok(secrets
        .map_err(|unrunnable| RunFailure::unrunnable(workspace.name.to_string(), unrunnable))?)
}

/// Reads the secrets that the task `name` lists, once a person approved them for
/// it, starts the services that it receives, when any is stopped,
/// or only names them with `--no-services`, and runs the task. It returns how the task ended and whether mxv caught a
/// signal while it ran, or the signal that arrived while the services
/// started, and then the task did not run.
fn run_task(
    output: &mut Run,
    environment: &Environment,
    args: &RunArgs,
    name: &str,
) -> Result<Result<(CommandEnd, bool), Interrupted>, crumbkit::Error> {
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
    let secrets = secrets_of(&context.workspace, &found)?;
    if let Some(secrets) = &secrets {
        secrets::ask_first(output, &context, secrets)?;
        processes::wait_for_person(output, &mut context);
    }
    let start = start.with_secrets(secrets.clone());
    // The start of the services changes the context, so the prepared task
    // borrows runs of its own.
    let runs = context.runs.clone();
    let start = if args.no_services {
        start.without_starting_services()
    } else {
        start
    };
    let call = TaskCall {
        repo: args.repo.clone(),
        no_services: args.no_services,
        now: args.now,
        words: args.words.clone(),
    };
    let mise_task = matches!(found.reference, TaskRef::Mise(_)).then(|| call.clone());
    let mut ready = Ready::prepare(&runs, &mut context, environment, start, mise_task)?;
    if let Some(secrets) = &secrets {
        ready.read_secrets(&context, secrets, call.clone())?;
    }
    if args.no_services {
        processes::warn_left_out(&ready.prepared);
        // The person chose to run without the start, so a check that fails
        // says nothing and does not stop the task.
        processes::name_stopped(
            "mxv run --no-services",
            &workspace,
            &ready.prepared.stopped().unwrap_or_default(),
        );
    } else if let Err(interrupted) = processes::start_services(
        environment,
        &mut context,
        &ready.lock,
        &ready.manifest,
        &ready.prepared,
        name,
    )? {
        return Ok(Err(interrupted));
    }
    match ready.run(&context, environment, Gate::of(gate, args.now), Kind::Task)? {
        (TaskEnd::Exited(end), caught) => Ok(Ok((end, caught))),
        (TaskEnd::Unstartable { reason }, _) => Err(ExecFailure::Unstartable {
            workspace,
            process: name.to_owned(),
            reason,
        }
        .into()),
        (TaskEnd::Withheld(failure), _) => {
            Err(processes::task_secret_failure(&context, *failure, call).into())
        }
    }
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
    match run_task(&mut output, environment, args, name) {
        Ok(Ok((end, caught))) => finish("task", end, caught),
        Ok(Err(interrupted)) => interrupted.finish(),
        Err(error) => output.fail(&mut sink, error.failure()),
    }
}
