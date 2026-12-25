//! `mxv run`: prepares one task and runs it under one place from the
//! machine's job limiter. The `listing` module lists a checkout's mise tasks.
//!
//! [`Runs::prepare_task`] adds the task to the workspace's plan under the
//! reserved app [`TASK_APP`](crate::phase_plan::TASK_APP), while the caller
//! holds the workspace's lock. Under the same lock, the caller starts the
//! services that [`PreparedTask::pending`] names, through [`Runs::up`].
//! [`PreparedTask::run`] then runs the task after the lock is released, so a
//! long test run never stops `mxv up` or `mxv down` of the workspace.
//!
//! A task has no sandbox and no timer, and it holds the caller's standard
//! streams, as `mxv exec` gives them to a command.
//!
//! These are the limits that this design accepts. Each says what it misses
//! and what would replace it.
//!
//! - A `mxv down` while the task waits for its place, or while it runs,
//!   leaves the task without its services, because nothing looks at them
//!   again after the lock is released. A record of the running task, which
//!   `down` could name, would replace this.
//! - A task with a terminal shares the caller's process group, so a Ctrl-C
//!   at the terminal reaches the task directly, and mxv sets no cancel flag,
//!   as phase's `ExecIo::Inherit` asks. A `SIGINT`, `SIGHUP` or `SIGQUIT`
//!   sent to mxv alone, such as `kill -INT` of mxv, does not reach the task,
//!   and mxv waits for the task to end, as `mxv exec` does. A `SIGTERM`
//!   sent to mxv alone sets the cancel flag, so phase sends the task `TERM`
//!   and then `KILL`, and the place ends once the task has. A task with a
//!   terminal shares mxv's process group, and phase signals the task alone,
//!   so a process that the task started can outlive it. A group of its own
//!   would take the terminal from it. A task without a terminal, whose
//!   caller also has no controlling terminal, runs in a process group of
//!   its own, so phase ends the whole group on a cancel and when the task
//!   exits, and a process that it started in the background does not
//!   outlive it. No signal to the caller's process group reaches such a
//!   task, so mxv cancels it on `SIGINT`, `SIGHUP` and `SIGQUIT` too, and
//!   a `SIGKILL` of mxv's group leaves it running.
//! - A `SIGKILL` of mxv frees the place while the task runs on, uncounted
//!   by the limiter, and no record names the task. A record of the running
//!   task, which a later mxv could end, would replace this.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phase::{
    AppName, Cancel, ChildStatus, ExecIo, ExecRequest, Pending, PendingWhy, PhaseError,
    ProcessName, WorkspaceId,
};

use super::exec::{AgentMarker, CommandEnd, EXEC_WAIT};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{self, Built, BuiltTask, TaskEntry, Unrunnable};
use crate::record::Workspace;
use crate::runs::{Admission, Asked, ProcessNote, Runs, WorkspaceLock};
use crate::service::Service;
use crate::store::Store;

mod listing;
#[cfg(test)]
mod tests;

use listing::MISE;
pub use listing::{MiseListing, MiseTaskName};

/// Which services' variables a task receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskServices {
    /// A declared task receives those of the services that it needs.
    Needs(Vec<String>),
    /// A mise task names no services, so it receives those of every service
    /// that the manifest declares.
    All,
}

/// A task that [`Runs::prepare_task`] prepares.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TaskStart {
    /// The directory that `dir` is relative to, an absolute path.
    pub root: PathBuf,
    /// The directory that the task runs in, relative to `root`.
    pub dir: PathBuf,
    /// The task's program and arguments.
    pub argv: Vec<String>,
    /// The services whose variables the task receives.
    pub services: TaskServices,
    /// The ports of the task's own checkout whose names differ in the
    /// merged manifest, as [`TaskHome::own_ports`](crate::TaskHome) holds
    /// them.
    pub own_ports: BTreeMap<String, String>,
}

impl TaskStart {
    /// Returns the task that runs `argv` in the directory `dir` of `root`
    /// with the variables of `services`.
    #[must_use]
    pub const fn new(
        root: PathBuf,
        dir: PathBuf,
        argv: Vec<String>,
        services: TaskServices,
    ) -> Self {
        Self {
            root,
            dir,
            argv,
            services,
            own_ports: BTreeMap::new(),
        }
    }

    /// Returns this task with the ports `own_ports` of its own checkout.
    #[must_use]
    pub fn with_own_ports(mut self, own_ports: BTreeMap<String, String>) -> Self {
        self.own_ports = own_ports;
        self
    }

    /// Returns the task that runs the mise task `name` with `args` at the
    /// top of the checkout `checkout`: `mise run <name> [args]`.
    #[must_use]
    pub fn mise(checkout: PathBuf, name: &MiseTaskName, args: &[String]) -> Self {
        let mut argv = vec![MISE.to_owned(), "run".to_owned(), name.as_str().to_owned()];
        argv.extend_from_slice(args);
        Self::new(checkout, PathBuf::from("."), argv, TaskServices::All)
    }
}

/// How a task that [`PreparedTask::run`] ran, or tried to run, ended.
#[derive(Debug)]
pub enum TaskEnd {
    /// The task ran, and this says how it ended.
    Exited(CommandEnd),
    /// The task could not start, such as when its program does not exist.
    Unstartable {
        /// Why, in phase's words, which hold no variable's value.
        reason: String,
    },
}

/// A task in the workspace's plan, ready to run.
pub struct PreparedTask<'a> {
    /// The run files and the phase that run the task.
    runs: &'a Runs,
    /// The workspace's stable id.
    id: WorkspaceId,
    /// The plan that holds the task, and its variables.
    built: Built,
    /// The app that holds the task.
    app: AppName,
    /// The process that runs the task.
    process: ProcessName,
    /// The task's program and arguments.
    argv: Vec<String>,
    /// The directory that the task runs in.
    directory: PathBuf,
    /// The workspace's name, which the limiter shows for the job as its
    /// label and as its workspace.
    workspace: WorkspaceName,
    /// What the plan found about each unit, by unit name, such as the
    /// provided variables it left unset.
    notes: BTreeMap<String, Vec<ProcessNote>>,
    /// The apps of the manifest's services when the task receives the
    /// variables of at least one, and none otherwise.
    services: Vec<AppName>,
    /// The backends of the services whose variables the task receives.
    backends: Vec<AppName>,
}

impl std::fmt::Debug for PreparedTask<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedTask")
            .field("id", &self.id)
            .field("argv", &self.argv)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

impl PreparedTask<'_> {
    /// Returns what the plan found about each unit of the workspace, by
    /// unit name, such as the provided variables it left unset. The caller
    /// shows them before it runs the task.
    #[must_use]
    pub const fn notes(&self) -> &BTreeMap<String, Vec<ProcessNote>> {
        &self.notes
    }

    /// Returns what [`Runs::up`] would start or restart of the services
    /// before the task can use them, in start order, and nothing when it
    /// would change nothing or the task receives no service's variables. The
    /// provisioning needs every backend of the workspace, so a task that
    /// receives one service waits for all of them. It reads phase's run
    /// record and the process table, and starts nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds phase's lock, and
    /// [`Error::Phase`] for another failure of phase.
    pub fn pending(&self) -> Result<Vec<Pending>, Error> {
        if self.services.is_empty() {
            return Ok(Vec::new());
        }
        self.runs
            .phase
            .pending(&self.built.plan, &self.services)
            .map_err(|error| self.runs.phase_error(&self.id, error))
    }

    /// Returns the backends that are not running among those of the services
    /// whose variables the task receives, in start order, for a caller that
    /// names them and starts nothing. It leaves out a backend that runs from
    /// older settings.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`PreparedTask::pending`].
    pub fn stopped(&self) -> Result<Vec<AppName>, Error> {
        Ok(self
            .pending()?
            .into_iter()
            .filter(|pending| pending.why == PendingWhy::Start)
            .map(|pending| pending.app)
            .filter(|app| self.backends.contains(app))
            .collect())
    }

    /// Waits for a place from `admission`, runs the task with the caller's
    /// standard streams and the place's variables, ends the place once, and
    /// returns how the task ended. `terminal` is what `mxv exec` passes for
    /// a command. `agent` is the coding agent that runs the caller, which the
    /// task receives as `AI_AGENT` unless the manifest gives the task that
    /// variable. It sets no deadline on the task.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] for a failure of phase other than a task
    /// that cannot start, and [`Error::Busy`] when another command holds
    /// phase's lock for longer than `exec` waits.
    pub fn run(
        self,
        admission: &mut dyn Admission,
        terminal: bool,
        agent: Option<AgentMarker>,
    ) -> Result<TaskEnd, Error> {
        let cancel = Cancel::new();
        let place = admission.admit(&Asked {
            cwd: &self.directory,
            label: self.workspace.as_str(),
            workspace: &self.workspace,
            command: &self.argv.join(" "),
            cancel: &cancel,
        });
        let mut variables = place.variables();
        variables.extend(agent.and_then(AgentMarker::variable));
        let request = ExecRequest::new(
            self.app,
            self.process,
            self.argv,
            ExecIo::Inherit { terminal },
        )
        .with_variables(variables);
        let ended = self.runs.phase.exec(
            &self.built.plan,
            request,
            &self.built.environment,
            clock::now() + EXEC_WAIT,
            &cancel,
        );
        match ended {
            Ok(finished) => {
                place.end(match finished.status() {
                    ChildStatus::Code(code) => Some(code),
                    ChildStatus::Signal(_) | _ => None,
                });
                Ok(TaskEnd::Exited(finished.into()))
            }
            Err(PhaseError::ExecUnstartable { reason, .. }) => {
                place.end(None);
                Ok(TaskEnd::Unstartable { reason })
            }
            Err(error) => {
                place.end(None);
                Err(self.runs.phase_error(&self.id, error))
            }
        }
    }
}

impl Runs {
    /// Adds `task` to the plan of `workspace`'s `manifest`, after giving
    /// the workspace its ports as `up` does. The caller holds the
    /// workspace's lock until this returns, and may release it before it
    /// runs the task.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of
    /// `workspace`, the errors of [`Store::update`] and [`Runs::status`],
    /// and [`Error::NoFreePort`] when no port can be allocated. A plan that
    /// phase cannot run returns `Ok(Err(_))`.
    pub fn prepare_task(
        &self,
        lock: &WorkspaceLock,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        task: TaskStart,
    ) -> Result<Result<PreparedTask<'_>, Unrunnable>, Error> {
        lock.check(&workspace.name)?;
        // `prepared` also builds the plan of the units alone. That plan is
        // not used, and its failure would be the same one as below.
        let (id, _) = self.prepared(store, workspace, manifest, false)?;
        let services: Vec<(&String, &Service)> = match &task.services {
            TaskServices::All => manifest.services.iter().collect(),
            TaskServices::Needs(names) => names
                .iter()
                .filter_map(|name| manifest.services.get_key_value(name))
                .collect(),
        };
        let backends = crate::service::backends(services.iter().map(|(_, service)| *service))
            .into_iter()
            .map(|backend| phase_plan::app_name(backend.app()))
            .collect::<Result<Vec<_>, _>>();
        let backends = match backends {
            Ok(backends) => backends,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let received = if services.is_empty() {
            Vec::new()
        } else {
            match phase_plan::service_app_names(manifest) {
                Ok(apps) => apps,
                Err(unrunnable) => return Ok(Err(unrunnable)),
            }
        };
        let entry = TaskEntry {
            root: &task.root,
            dir: &task.dir,
            argv: task.argv.clone(),
            services,
            own_ports: &task.own_ports,
        };
        let inputs = self.inputs(workspace, &id, manifest);
        let BuiltTask {
            built,
            app,
            process,
        } = match phase_plan::build_with_task(&inputs, &entry) {
            Ok(built) => built,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let notes = built.notes.clone();
        Ok(Ok(PreparedTask {
            runs: self,
            id,
            notes,
            built,
            app,
            process,
            directory: task.root.join(&task.dir),
            argv: task.argv,
            workspace: workspace.name.clone(),
            services: received,
            backends,
        }))
    }
}
