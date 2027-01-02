//! `mxv run`: prepares one task, checks its services, lists a checkout's mise
//! tasks, and runs the task under one place from the machine's job limiter.
//! The `secrets` module compares the approvals of a task's secrets and reads
//! them.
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
//! mxv never trusts a mise config on the person's behalf. It gives mise no
//! `MISE_YES` and no `MISE_TRUSTED_CONFIG_PATHS`, and its standard input is
//! empty, so mise cannot ask. A config that mise refuses leaves its tasks
//! unknown to mxv, and mise's message reaches the person.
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
//! - `mise tasks ls --json` also lists the person's global tasks and those
//!   of parent directories, so a global task of a workspace with several
//!   checkouts needs `--repo`, because it is found in each of them. Reading
//!   each entry's `global` field would replace this, and mxv reads only
//!   `name`.
//! - A process that a mise config starts in the background and that keeps
//!   mise's pipes open outlives the listing. mxv reads mise's pipes for at
//!   most one second (`crumbkit_process::DRAIN_GRACE`) after mise exits,
//!   and reads the listing that mise printed by then. mxv does not end that
//!   process, because it did not start it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use crumbkit_process::{Capture, OverLimit, RunError, RunOptions, Scope};
use phase::{
    AppName, Cancel, ChildStatus, ExecIo, ExecRequest, Pending, PendingWhy, PhaseError,
    ProcessName, WorkspaceId,
};
use secrecy::ExposeSecret;
use serde::Deserialize;

use super::exec::{AgentMarker, CommandEnd, EXEC_WAIT};
use crate::clock::{self, deadline_in};
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::secrets::{SecretFailure, TaskSecrets, WithSecrets, of_task};
use crate::phase_plan::{self, Built, BuiltTask, LeftOut, TaskEntry, Unrunnable};
use crate::printable::in_quotes;
use crate::process::ran_to_its_end;
use crate::record::Workspace;
use crate::runs::{Admission, Asked, ProcessNote, Runs, WorkspaceLock};
use crate::service::{Backend, POSTGRES_APP, Service};
use crate::store::Store;

mod secrets;
#[cfg(test)]
mod tests;

use secrets::ReceivedSecrets;

/// The program that lists and runs a checkout's mise tasks.
const MISE: &str = "mise";

/// How long mise may take to list a checkout's tasks. When it passes, mxv
/// ends mise and treats the listing as refused.
const LIST_WAIT: Duration = Duration::from_secs(30);

/// The most bytes of mise's listing that mxv reads. A longer listing does
/// not parse and counts as refused.
const MOST_LISTING_BYTES: u64 = 4 * 1024 * 1024;

/// The most bytes of mise's refusal that mxv keeps.
const MOST_MESSAGE_BYTES: u64 = 4 * 1024;

/// The name of a mise task, which may hold `:`, as `lint:fix` does. It is
/// one that mise listed, or one that a person typed to compare with those.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MiseTaskName(String);

impl MiseTaskName {
    /// Returns the name `text`, or `None` when it is empty, holds a space
    /// or a control character, or starts with `-`, which `mise run` would
    /// read as a flag.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let usable = !text.is_empty()
            && !text.starts_with('-')
            && !text
                .chars()
                .any(|character| character.is_whitespace() || character.is_control());
        usable.then(|| Self(text.to_owned()))
    }

    /// Returns the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for MiseTaskName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// What `mise tasks ls --json` answered in a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MiseListing {
    /// mise listed these tasks.
    Listed(Vec<MiseTaskName>),
    /// mise is not installed, or the checkout's directory is gone.
    Missing,
    /// mise refused, or answered something that mxv cannot read.
    Refused {
        /// What mise wrote, or why mxv could not read its answer.
        message: String,
    },
}

/// One entry of mise's listing. mxv reads only the name, and ignores every
/// other field.
#[derive(Deserialize)]
struct Listed {
    /// The task's name.
    name: String,
}

/// Returns the listing that mise answered with the exit status `status`,
/// standard output `stdout` and standard error `stderr`.
fn listing(status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> MiseListing {
    if !status.success() {
        return MiseListing::Refused {
            message: in_quotes(String::from_utf8_lossy(stderr).trim()),
        };
    }
    match serde_json::from_slice::<Vec<Listed>>(stdout) {
        Ok(listed) => MiseListing::Listed(
            listed
                .iter()
                .filter_map(|entry| MiseTaskName::new(&entry.name))
                .collect(),
        ),
        Err(error) => MiseListing::Refused {
            message: format!(
                "mxv cannot read what `mise tasks ls --json` printed: {}",
                in_quotes(&error)
            ),
        },
    }
}

/// Returns what `command`, a `mise tasks ls --json`, answers within `wait`.
///
/// mise stays in mxv's process group and is killed alone when `wait`
/// passes. Each stream keeps its first bytes and reads the rest into
/// nothing, so mise never blocks on a full pipe. Once mise exits, a process
/// that holds its pipes open holds mxv for at most
/// [`crumbkit_process::DRAIN_GRACE`], and mxv reads what mise printed.
fn listing_within(command: std::process::Command, wait: Duration) -> MiseListing {
    let kept = |most: u64| {
        Capture::whole(usize::try_from(most).unwrap_or(usize::MAX)).over(OverLimit::Sink)
    };
    let options = RunOptions::new()
        .stdout(kept(MOST_LISTING_BYTES))
        .stderr(kept(MOST_MESSAGE_BYTES))
        .scope(Scope::Child)
        .deadline(deadline_in(wait));
    let late = || MiseListing::Refused {
        message: format!(
            "mise did not list the tasks within {} seconds",
            wait.as_secs()
        ),
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/runs/phased/task.rs starts mise to list a checkout's tasks, and owns its deadline and cleanup (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    let finished = match ran {
        Ok(finished) => finished,
        Err(RunError::Start(error)) if error.kind() == io::ErrorKind::NotFound => {
            return MiseListing::Missing;
        }
        Err(RunError::Start(error)) => {
            return MiseListing::Refused {
                message: format!("mxv cannot start mise: {error}"),
            };
        }
        Err(_) => return late(),
    };
    let Some(status) = ran_to_its_end(&finished) else {
        return late();
    };
    let (stdout, stderr) = finished.into_output();
    listing(status, stdout.bytes(), stderr.bytes())
}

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

/// The services whose variables a task receives.
struct ReceivedServices {
    /// The apps of the manifest's services in the plan when the task
    /// receives the variables of at least one service, and none otherwise.
    apps: Vec<AppName>,
    /// The backends of the services that the task receives.
    backends: Vec<AppName>,
    /// One sentence for each backend of those services that the plan leaves
    /// out and that does not run.
    left_out: Vec<String>,
}

impl ReceivedServices {
    /// Returns the services of a task that receives those of `backends`, of
    /// `manifest`, planned in `built`. `left` are the backends that the plan
    /// leaves out and that do not run.
    fn of(
        manifest: &Manifest,
        backends: &BTreeSet<Backend>,
        built: &Built,
        left: impl Iterator<Item = LeftOut>,
    ) -> Result<Self, Unrunnable> {
        let apps = if backends.is_empty() {
            Vec::new()
        } else {
            phase_plan::service_app_names(manifest)?
        };
        Ok(Self {
            apps: apps
                .into_iter()
                .filter(|app| built.plan.app(app).is_some())
                .collect(),
            backends: backends
                .iter()
                .map(|backend| phase_plan::app_name(backend.app()))
                .collect::<Result<_, _>>()?,
            left_out: left
                .filter(|left| backends.contains(&left.backend))
                .map(|left| left.message())
                .collect(),
        })
    }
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

    /// Returns what [`Runs::up`](crate::Runs::up) would start or restart of
    /// the services before the task can use them, in start order, and nothing
    /// when it would change nothing or the task receives no service's
    /// variables. The provisioning needs every backend of the workspace, so a
    /// task that receives one service waits for all of them, but for a backend
    /// that the plan leaves out. It reads phase's run record and the process
    /// table, and starts nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds phase's lock, and
    /// [`Error::Phase`] for another failure of phase.
    pub fn pending(&self) -> Result<Vec<Pending>, Error> {
        if self.services.apps.is_empty() {
            return Ok(Vec::new());
        }
        self.runs
            .phase
            .pending(
                &self.built.plan,
                &self.services.apps,
                &self.built.environment,
            )
            .map_err(|error| self.runs.phase_error(&self.id, error))
    }

    /// Returns the sentences of a [`ProcessNote::ExtensionOutdated`] for each
    /// extension of the host's PostgreSQL that has a known fault, when the
    /// start of `pending`, from [`PreparedTask::pending`], starts or restarts
    /// that server. A server that runs, or that another command is starting,
    /// gives none.
    #[must_use]
    pub fn outdated_extensions(&self, pending: &[Pending]) -> Vec<String> {
        let starts = pending
            .iter()
            .any(|pending| pending.app.as_str() == POSTGRES_APP && pending.why != PendingWhy::Wait);
        let notes = self.built.extension_notes.iter().filter(|_| starts);
        notes.map(|note| note.message().to_owned()).collect()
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
            .filter(|app| self.services.backends.contains(app))
            .collect())
    }

    /// Returns the backends of the services whose variables the task
    /// receives, in start order.
    #[must_use]
    pub fn backends(&self) -> &[AppName] {
        &self.services.backends
    }

    /// Returns one sentence for each backend of the services whose variables
    /// the task receives that this machine cannot start and that does not
    /// run, such as one whose program is not on `PATH`. It names the backend
    /// and why. Only a task from [`TaskStart::without_starting_services`] has
    /// any, because [`Runs::prepare_task`] refuses another one.
    ///
    /// [`TaskStart::without_starting_services`]: crate::TaskStart::without_starting_services
    /// [`Runs::prepare_task`]: crate::Runs::prepare_task
    #[must_use]
    pub fn left_out(&self) -> &[String] {
        &self.services.left_out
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
    /// Asks mise for the tasks of `checkout`, with the variables that a
    /// task receives from mxv's own environment and no terminal.
    #[must_use]
    pub fn mise_tasks(&self, checkout: &Path) -> MiseListing {
        #[expect(
            clippy::disallowed_methods,
            reason = "crates/multiverse/src/runs/phased/task.rs starts mise to list a checkout's tasks, and owns its deadline and cleanup (PROC-1)"
        )]
        let mut command = std::process::Command::new(MISE);
        command
            .args(["tasks", "ls", "--json"])
            .current_dir(checkout)
            .env_clear()
            .envs(self.caller.inherited())
            .envs(
                self.caller
                    .passed()
                    .map(|(name, value)| (name.as_str(), value.expose_secret())),
            );
        listing_within(command, LIST_WAIT)
    }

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
