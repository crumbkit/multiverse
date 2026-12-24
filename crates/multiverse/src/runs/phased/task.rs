//! `mxv run`: lists a checkout's mise tasks, and runs one task under one
//! place from the machine's job limiter.
//!
//! [`Runs::prepare_task`] adds the task to the workspace's plan under the
//! reserved app [`TASK_APP`](crate::phase_plan::TASK_APP), while the caller
//! holds the workspace's lock. [`PreparedTask::run`] then runs it after the
//! lock is released, so a long test run never stops `mxv up` or `mxv down`
//! of the workspace.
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
//! - `mise tasks ls --json` also lists the person's global tasks and those
//!   of parent directories, so a global task of a workspace with several
//!   checkouts needs `--repo`, because it is found in each of them. Reading
//!   each entry's `global` field would replace this, and mxv reads only
//!   `name`.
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
//! - A process that a mise config starts in the background and that keeps
//!   mise's pipes open outlives the listing. mxv reads mise's pipes for at
//!   most one second (`crumbkit_process::DRAIN_GRACE`) after mise exits,
//!   and reads the listing that mise printed by then. mxv does not end that
//!   process, because it did not start it.
//! - A `SIGKILL` of mxv frees the place while the task runs on, uncounted
//!   by the limiter, and no record names the task. A record of the running
//!   task, which a later mxv could end, would replace this.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use crumbkit_process::{Capture, OverLimit, RunError, RunOptions, Scope};
use phase::{
    AppName, Cancel, ChildStatus, ExecIo, ExecRequest, PhaseError, ProcessName, WorkspaceId,
};
use secrecy::ExposeSecret;
use serde::Deserialize;

use super::exec::{AgentMarker, EXEC_WAIT};
use crate::clock::{self, deadline_in};
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{self, Built, BuiltTask, TaskEntry, Unrunnable};
use crate::printable::in_quotes;
use crate::process::ran_to_its_end;
use crate::record::Workspace;
use crate::runs::{Admission, Asked, ProcessNote, Runs, WorkspaceLock};
use crate::service::Service;
use crate::store::Store;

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
    /// The task ran and ended with this status: its exit code, or the
    /// signal that ended it.
    Exited(ChildStatus),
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
                let status = finished.status();
                place.end(match status {
                    ChildStatus::Code(code) => Some(code),
                    ChildStatus::Signal(_) | _ => None,
                });
                Ok(TaskEnd::Exited(status))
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
        }))
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "the tests read the real clock")]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    use std::time::{Duration, Instant};

    use super::{MiseListing, MiseTaskName, listing, listing_within};

    fn passed() -> ExitStatus {
        ExitStatus::from_raw(0)
    }

    fn name(text: &str) -> MiseTaskName {
        MiseTaskName::new(text).unwrap()
    }

    #[test]
    fn a_listing_is_read_for_its_names_alone() {
        let answer = br#"[{"name":"lint:fix","run":[1],"aliases":{"odd":true}},{"name":"test"}]"#;
        assert_eq!(
            listing(passed(), answer, b""),
            MiseListing::Listed(vec![name("lint:fix"), name("test")])
        );
    }

    #[test]
    fn a_listed_name_that_mise_would_read_as_a_flag_is_left_out() {
        let answer = br#"[{"name":"--version"},{"name":"test"}]"#;
        assert_eq!(
            listing(passed(), answer, b""),
            MiseListing::Listed(vec![name("test")])
        );
    }

    #[test]
    fn a_failing_listing_keeps_what_mise_wrote() {
        assert_eq!(
            listing(ExitStatus::from_raw(256), b"", b"not trusted\n"),
            MiseListing::Refused {
                message: "\"not trusted\"".to_owned()
            }
        );
    }

    #[test]
    fn a_listing_that_is_not_the_expected_json_counts_as_refused() {
        assert!(matches!(
            listing(passed(), b"{}", b""),
            MiseListing::Refused { .. }
        ));
    }

    /// Returns a command that runs the shell script `script`.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test stands a shell script in for mise"
    )]
    fn script(script: &str) -> std::process::Command {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_listing_within_the_wait_is_read() {
        assert_eq!(
            listing_within(
                script("echo '[{\"name\":\"test\"}]'"),
                Duration::from_secs(30)
            ),
            MiseListing::Listed(vec![name("test")])
        );
    }

    #[test]
    fn a_listing_whose_background_process_keeps_the_pipes_open_is_read() {
        let begun = Instant::now();
        let answer = listing_within(script("sleep 20 & echo '[]'"), Duration::from_secs(30));
        assert_eq!(answer, MiseListing::Listed(Vec::new()));
        assert!(begun.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_listing_past_the_wait_is_refused_with_the_wait_it_missed() {
        let begun = Instant::now();
        let answer = listing_within(script("exec sleep 20"), Duration::from_secs(1));
        assert_eq!(
            answer,
            MiseListing::Refused {
                message: "mise did not list the tasks within 1 seconds".to_owned()
            }
        );
        assert!(begun.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_listing_of_a_program_that_does_not_exist_is_missing() {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test names a program that does not exist in place of mise"
        )]
        let command = std::process::Command::new("mxv-no-such-mise");
        assert_eq!(
            listing_within(command, Duration::from_secs(30)),
            MiseListing::Missing
        );
    }

    #[test]
    fn a_mise_name_may_hold_a_colon_and_never_starts_with_a_dash() {
        assert!(MiseTaskName::new("lint:fix").is_some());
        assert!(MiseTaskName::new("-j").is_none());
        assert!(MiseTaskName::new("").is_none());
        assert!(MiseTaskName::new("a b").is_none());
    }
}
