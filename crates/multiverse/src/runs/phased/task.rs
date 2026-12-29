//! `mxv run`: prepares one task and runs it under one place from the
//! machine's job limiter. The `listing` module lists a checkout's mise tasks,
//! the `services` module says what the task's services need, and the `secrets`
//! module compares the approvals of its secrets and reads them.
//!
//! [`Runs::prepare_task`] adds the task to the workspace's plan under the
//! reserved app [`TASK_APP`](crate::phase_plan::TASK_APP), while the caller
//! holds the workspace's lock. Under the same lock, the caller starts the
//! services that [`PreparedTask::pending`] names, through [`Runs::up`], after
//! [`Runs::read_task_secrets`] read the values that the task receives.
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
//! - The approvals of a task's secrets are compared right before the values are
//!   read, and once more when the task has its place. A `mxv revoke` after that,
//!   such as while phase waits for its lock or while the task runs, does not
//!   take the values back. A record of the running task, which a revoke could
//!   end, would replace this.
//! - A `SIGKILL` of mxv frees the place while the task runs on, uncounted
//!   by the limiter, and no record names the task. A record of the running
//!   task, which a later mxv could end, would replace this. The task keeps
//!   the secrets that it received.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use phase::{
    AppName, Cancel, ChildStatus, ExecIo, ExecRequest, PhaseError, ProcessName, WorkspaceId,
};

use super::exec::{AgentMarker, CommandEnd, EXEC_WAIT};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::secrets::{SecretFailure, TaskSecrets, WithSecrets, of_task};
use crate::phase_plan::{self, Built, BuiltTask, TaskEntry, Unrunnable};
use crate::record::Workspace;
use crate::runs::{Admission, Asked, ProcessNote, Runs, WorkspaceLock};
use crate::service::Service;
use crate::store::Store;

mod listing;
mod secrets;
mod services;
#[cfg(test)]
mod tests;

use listing::MISE;
pub use listing::{MiseListing, MiseTaskName};
use secrets::ReceivedSecrets;
use services::ReceivedServices;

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
    /// Whether the caller starts the services that the task receives, and
    /// so needs each of their backends. It is true unless
    /// [`TaskStart::without_starting_services`] is called.
    pub starts_services: bool,
    /// The secrets that the task lists, or `None` when it lists none.
    pub secrets: Option<TaskSecrets>,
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
            starts_services: true,
            secrets: None,
        }
    }

    /// Returns this task with the secrets that it lists, or none.
    #[must_use]
    pub fn with_secrets(mut self, secrets: Option<TaskSecrets>) -> Self {
        self.secrets = secrets;
        self
    }

    /// Returns this task for a caller that starts no service. The task then
    /// runs also when this machine cannot start a service whose variables it
    /// receives.
    #[must_use]
    pub const fn without_starting_services(mut self) -> Self {
        self.starts_services = false;
        self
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
    /// An approval of one of the task's secrets was gone when the task had its
    /// place, so the task did not start.
    Withheld(Box<SecretFailure>),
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
    /// The services whose variables the task receives.
    services: ReceivedServices,
    /// The secrets that the task receives.
    secrets: ReceivedSecrets,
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
    /// unit name, such as the provided variables it left unset or that it
    /// left the unit out. The caller shows them before it runs the task.
    #[must_use]
    pub const fn notes(&self) -> &BTreeMap<String, Vec<ProcessNote>> {
        &self.notes
    }

    /// Waits for a place from `admission`, runs the task with the caller's
    /// standard streams and the place's variables, ends the place once, and
    /// returns how the task ended. `terminal` is what `mxv exec` passes for
    /// a command. `agent` is the coding agent that runs the caller, which the
    /// task receives as `AI_AGENT` unless the manifest gives the task that
    /// variable. It sets no deadline on the task. The values of the task's
    /// secrets go to the task alone, and are dropped when this returns. A task
    /// whose secrets [`Runs::read_task_secrets`] did not read does not start,
    /// and neither does one that lost an approval while it waited.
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
        let Some(secrets) = self.secrets.values() else {
            return Ok(TaskEnd::Unstartable {
                reason: "its secrets were not read".to_owned(),
            });
        };
        let environment = WithSecrets {
            manifest: &self.built.environment,
            secrets,
            unread: &BTreeMap::new(),
        };
        let cancel = Cancel::new();
        let place = admission.admit(&Asked {
            cwd: &self.directory,
            label: self.workspace.as_str(),
            workspace: &self.workspace,
            command: &self.argv.join(" "),
            needs_place: true,
            cancel: &cancel,
        });
        if let Some(failure) = self.secrets.withdrawn(self.runs) {
            place.end(None);
            return Ok(TaskEnd::Withheld(failure));
        }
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
            &environment,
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
    /// The plan leaves out a backend that this machine cannot start, such as
    /// one whose program is not on `PATH`, unless `task` receives one of its
    /// services and the caller starts them. It also leaves out each host
    /// process whose starmap file or binds are refused, which
    /// [`PreparedTask::notes`] names. The ports and the task's variables are
    /// those of the whole manifest.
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
        let settled = self.settled(store, workspace, manifest)?;
        let services: Vec<(&String, &Service)> = match &task.services {
            TaskServices::All => manifest.services.iter().collect(),
            TaskServices::Needs(names) => names
                .iter()
                .filter_map(|name| manifest.services.get_key_value(name))
                .collect(),
        };
        let received = crate::service::backends(services.iter().map(|(_, service)| *service));
        let needed = if task.starts_services {
            received.clone()
        } else {
            BTreeSet::new()
        };
        self.provision_recreated(workspace, manifest, &needed)?;
        let inputs = self.inputs(workspace, &settled.id, manifest);
        let secrets = match &task.secrets {
            Some(task) => match of_task(&inputs, task) {
                Ok(unit) => ReceivedSecrets::unread(unit, task),
                Err(unrunnable) => return Ok(Err(unrunnable)),
            },
            None => ReceivedSecrets::none(),
        };
        let entry = TaskEntry {
            root: &task.root,
            dir: &task.dir,
            argv: task.argv.clone(),
            services,
            own_ports: &task.own_ports,
            secrets: task.secrets.as_ref().map_or(&[], TaskSecrets::names),
        };
        let BuiltTask {
            built,
            app,
            process,
            left_out,
        } = match phase_plan::build_with_task(&inputs, &entry, &needed) {
            Ok(built) => built,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let left_out = settled.stopped(left_out);
        let services = match ReceivedServices::of(manifest, &received, &built, left_out) {
            Ok(services) => services,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let notes = built.notes.clone();
        Ok(Ok(PreparedTask {
            runs: self,
            id: settled.id,
            notes,
            built,
            app,
            process,
            directory: task.root.join(&task.dir),
            argv: task.argv,
            workspace: workspace.name.clone(),
            services,
            secrets,
        }))
    }
}
