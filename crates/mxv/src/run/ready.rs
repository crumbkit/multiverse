//! A task of `mxv run`, or a command of `mxv exec` with no unit, from the
//! workspace's lock to its end: [`Ready::prepare`] gives the workspace its
//! ports and plans the task under the lock, and [`Ready::run`] releases the
//! lock and runs the task through deadband. Between the two, `mxv run` reads the
//! secrets that the task lists, as the `secrets` module does, and then starts
//! the services that the task receives, and `mxv exec` and
//! `mxv run --no-services` name those that are stopped.

use multiverse::{
    Manifest, PreparedTask, Runs, Store, TaskEnd, TaskStart, WorkspaceLock, printable,
};

use crate::admission::Deadband;
use crate::environment::Environment;
use crate::exec::agent_marker;
use crate::failures::MxvFailure;
use crate::processes::{self, Context};
use crate::run_failures::{RunFailure, TaskCall};
use crate::signals::Kind;

/// A task that is planned and has not started, and the workspace's lock.
pub(crate) struct Ready<'runs> {
    /// The workspace's lock, which covers the ports, the plan and the start
    /// of the services.
    pub(crate) lock: WorkspaceLock,
    /// The workspace's manifest, which is empty when it has none.
    pub(crate) manifest: Manifest,
    /// The task.
    pub(crate) prepared: PreparedTask<'runs>,
}

impl<'runs> Ready<'runs> {
    /// Takes the lock of the workspace of `context`, gives the workspace its
    /// ports, and plans `start` with `runs`. `mise_task` is the mise task that
    /// `start` runs, or `None` for a declared task and for a command.
    pub(crate) fn prepare(
        runs: &'runs Runs,
        context: &mut Context,
        environment: &Environment,
        start: TaskStart,
        mise_task: Option<TaskCall>,
    ) -> Result<Self, crumbkit::Error> {
        let lock = context.lock_live_waiting()?;
        context.mark(&lock)?;
        let manifest = context
            .workspace
            .manifest()
            .map_err(RunFailure::manifest_of(&context.workspace))?
            .unwrap_or_default();
        let store = Store::new(environment.records()?);
        let record = &mut context.workspace;
        let prepared = runs
            .prepare_task(&lock, &store, record, &manifest, start)
            .map_err(MxvFailure::from)?
            .map_err(|unrunnable| {
                RunFailure::unrunnable_task(record.name.to_string(), unrunnable, mise_task)
            })?;
        Ok(Self {
            lock,
            manifest,
            prepared,
        })
    }

    /// Releases the lock, runs the task on the host, through deadband when
    /// `gate` is true, and returns how it ended and whether a signal reached
    /// mxv while it ran. `kind` says which signals to mxv cancel it: a
    /// `SIGTERM` cancels a task of `mxv run` and a command of `mxv exec`
    /// alike, and when phase runs it in a process group of its own, because
    /// it has no terminal, `SIGINT`, `SIGHUP` and `SIGQUIT` cancel it too.
    pub(crate) fn run(
        self,
        context: &Context,
        environment: &Environment,
        gate: bool,
        kind: Kind,
    ) -> Result<(TaskEnd, bool), crumbkit::Error> {
        let Self { lock, prepared, .. } = self;
        // The lock ends before the task starts, so a long test run never
        // stops `up` or `down`.
        drop(lock);
        // The plan's notes, such as each provided variable that it left
        // unset, go on standard error before the task starts, so they come
        // before anything the task prints.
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
        // A person who runs a task in a workspace is using it, so mxv
        // touches it while the task runs.
        let _toucher = context
            .runs
            .keep_touched(&context.workspace.name, processes::TOUCH_EVERY);
        let terminal = crate::stdin_is_terminal() && crate::stdout_is_terminal();
        let kind = kind.in_own_group(multiverse::phase::exec_runs_in_own_group(terminal));
        let mut admission = Deadband::for_task(environment, gate, kind);
        let ended = prepared
            .run(&mut admission, terminal, agent_marker())
            .map_err(MxvFailure::from)?;
        Ok((ended, admission.heard()))
    }
}

/// Returns the line of standard error that prints `note`, a note of the
/// plan about the unit `unit`, with each control and format character of
/// both escaped.
pub(super) fn info_line(unit: &str, note: &str) -> String {
    format!("info: {}: {}", printable(unit), printable(note))
}
