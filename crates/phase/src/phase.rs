//! [`Phase`], which mxv and other hosts call: its settings, its accessors and
//! the engine that its operations run on.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::engine::container::{ComposeRunner, LabelPrefix};
use crate::engine::keeper::KeeperCommand;
use crate::engine::run::{Engine, Settings};
use crate::engine::wait_notice::{Notices, WaitNotice};
use crate::name::WorkspaceId;
use crate::record::process::System;
use crate::record::store::RunStore;

mod exec;
mod operations;
mod permissions;
#[cfg(test)]
mod tests;

/// How long an operation waits for the workspace's lifecycle lock, which
/// another `up`, `down` or `restart` holds, before it fails, unless the
/// builder states another wait.
pub const DEFAULT_LOCK_WAIT: Duration = Duration::from_secs(5);

/// How long `up` watches a process without a readiness probe before it
/// counts the process as started, unless the builder states another wait. A
/// process that exits within it fails to start.
pub const DEFAULT_START_GRACE: Duration = Duration::from_millis(500);

/// How long phase waits after `KILL` before it reports a process as
/// unstoppable, unless the builder states another wait.
pub const DEFAULT_KILL_WAIT: Duration = Duration::from_secs(5);

/// Runs workspaces' apps. It keeps each workspace's run record, logs and
/// lock under its state directory, keyed by the workspace's stable id, and
/// keeps no global state.
#[derive(Clone, Debug)]
pub struct Phase {
    /// The directory that holds phase's state, such as the run record of
    /// each workspace at `runs/<workspace-id>.json`.
    state_dir: PathBuf,
    /// How long an operation waits for the lifecycle lock.
    lock_wait: Duration,
    /// How long `up` watches a process without a probe.
    start_grace: Duration,
    /// The image that replaces the volume-owner helper's image in a test.
    #[cfg(test)]
    volume_helper_image: Option<crate::source::ImageReference>,
    /// How long phase waits after `KILL`.
    kill_wait: Duration,
    /// The program that runs keepers, or `None` until the builder names
    /// one.
    keeper: Option<KeeperCommand>,
    /// The variables that keepers and their apps inherit from the program
    /// that links phase: only ever `PATH` and `HOME`.
    inherited: BTreeMap<String, String>,
    /// The only variables that the `docker exec` which writes a container's
    /// secret receives, or `None` for the host program's whole
    /// environment.
    docker_environment: Option<BTreeMap<String, String>>,
    /// The paths that sandboxed apps may never read or write, besides those
    /// that phase always protects.
    protected: Vec<PathBuf>,
    /// The prefix of the keys of the labels of the docker objects that
    /// phase creates, finds and removes.
    labels: LabelPrefix,
    /// What phase tells of a long wait, or `None` when the builder names
    /// nothing.
    wait_notice: Option<WaitNotice>,
}

/// The deadlines of one `up`. A deadline that cuts off a start makes that
/// app's outcome uncertain, and phase does not retry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UpDeadlines {
    /// When building every selected checkout must have finished.
    pub build: Instant,
    /// When every selected process must be ready.
    pub ready: Instant,
}

impl UpDeadlines {
    /// Returns the deadlines that end building at `build` and readiness at
    /// `ready`.
    #[must_use]
    pub const fn new(build: Instant, ready: Instant) -> Self {
        Self { build, ready }
    }
}

impl Phase {
    /// Returns a `Phase` that keeps its state under `state_dir`, such as
    /// `~/.local/state/mxv/phase`, with [`DEFAULT_LOCK_WAIT`],
    /// [`DEFAULT_START_GRACE`] and [`DEFAULT_KILL_WAIT`].
    #[must_use]
    pub const fn new(state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            lock_wait: DEFAULT_LOCK_WAIT,
            start_grace: DEFAULT_START_GRACE,
            #[cfg(test)]
            volume_helper_image: None,
            kill_wait: DEFAULT_KILL_WAIT,
            keeper: None,
            inherited: BTreeMap::new(),
            docker_environment: None,
            protected: Vec::new(),
            labels: LabelPrefix::mxv(),
            wait_notice: None,
        }
    }

    /// Returns this `Phase` with `labels` as the prefix of the keys of the
    /// labels of the docker objects it creates, such as `example.` in
    /// `example.workspace-id`. phase finds, sweeps and removes only objects
    /// whose labels carry this prefix, so the objects of a program that
    /// gives another prefix are never touched. Without it, phase uses
    /// [`LabelPrefix::mxv`].
    #[must_use]
    pub fn with_labels(mut self, labels: LabelPrefix) -> Self {
        self.labels = labels;
        self
    }

    /// Returns the prefix of the keys of the labels of the docker objects
    /// that phase creates.
    #[must_use]
    pub const fn labels(&self) -> &LabelPrefix {
        &self.labels
    }

    /// Returns this `Phase` with `protected` as paths that a sandboxed app
    /// may never read or write, such as the host program's own state and
    /// data directories. phase always protects its own state directory,
    /// `~/.ssh`, the Keychains, the directory of the agent's socket and
    /// the workspace directory outside the app's checkout, and refuses to
    /// start a sandboxed app whose allowed paths would reach one.
    #[must_use]
    pub fn with_protected(mut self, protected: Vec<PathBuf>) -> Self {
        self.protected = protected;
        self
    }

    /// Returns this `Phase` with `program` as the program that runs
    /// keepers, followed by `leading`, the words of its hidden subcommand,
    /// such as `mxv` and `phase keep`. `up` cannot start a host process
    /// until the builder names it.
    #[must_use]
    pub fn with_keeper(mut self, program: PathBuf, leading: Vec<OsString>) -> Self {
        self.keeper = Some(KeeperCommand::new(program, leading));
        self
    }

    /// Returns this `Phase` with `inherited` as the variables that keepers
    /// and their apps inherit, which the program that links phase reads in
    /// `main`. phase reads no environment itself. Only `PATH` and `HOME`
    /// may be inherited, and `up` fails a host process's start when
    /// `inherited` names another variable.
    #[must_use]
    pub fn with_inherited(mut self, inherited: BTreeMap<String, String>) -> Self {
        self.inherited = inherited;
        self
    }

    /// Returns this `Phase` with `vars`, which the program that links phase
    /// reads in `main`, as the only environment of the `docker exec` that
    /// writes a container's secret file. phase keeps `PATH`, `HOME` and the
    /// variables whose names start with `DOCKER_`, which choose the docker
    /// program, its configuration and its daemon, and drops the rest.
    /// Without it, that `docker exec` inherits the host program's
    /// environment, as phase's other `docker` commands do. The secret's
    /// value reaches neither environment, because phase writes it to the
    /// command's standard input.
    #[must_use]
    pub fn with_docker_environment(mut self, vars: BTreeMap<String, String>) -> Self {
        self.docker_environment = Some(
            vars.into_iter()
                .filter(|(name, _)| name == "PATH" || name == "HOME" || name.starts_with("DOCKER_"))
                .collect(),
        );
        self
    }

    /// Returns this `Phase` with `wait` as how long an operation waits for
    /// the lifecycle lock.
    #[must_use]
    pub const fn with_lock_wait(mut self, wait: Duration) -> Self {
        self.lock_wait = wait;
        self
    }

    /// Returns this `Phase` with `grace` as how long `up` watches a process
    /// without a readiness probe.
    #[must_use]
    pub const fn with_start_grace(mut self, grace: Duration) -> Self {
        self.start_grace = grace;
        self
    }

    /// Returns this `Phase` with `notice` as what it tells when `up` or
    /// `restart` has waited long for a process. Without it, phase tells
    /// nothing until the operation returns.
    #[must_use]
    pub fn with_wait_notice(mut self, notice: WaitNotice) -> Self {
        self.wait_notice = Some(notice);
        self
    }

    /// Returns this `Phase` with `image` as the image that it makes sure
    /// Docker has before it runs a volume-owner helper, so a test can make
    /// that step fail.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_volume_helper_image(mut self, image: crate::source::ImageReference) -> Self {
        self.volume_helper_image = Some(image);
        self
    }

    /// Returns this `Phase` with `wait` as how long phase waits after
    /// `KILL`.
    #[must_use]
    pub const fn with_kill_wait(mut self, wait: Duration) -> Self {
        self.kill_wait = wait;
        self
    }

    /// Returns the directory that holds phase's state.
    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// Returns the path of the run record of the workspace `workspace`,
    /// `<state_dir>/runs/<workspace>.json`, which the run store computes.
    /// A host labels a workspace's Docker objects with it.
    #[must_use]
    pub fn run_record(&self, workspace: &WorkspaceId) -> PathBuf {
        RunStore::new(&self.state_dir).path(workspace)
    }

    /// Returns how long an operation waits for the lifecycle lock.
    #[must_use]
    pub const fn lock_wait(&self) -> Duration {
        self.lock_wait
    }

    /// Returns how long `up` watches a process without a readiness probe.
    #[must_use]
    pub const fn start_grace(&self) -> Duration {
        self.start_grace
    }

    /// Returns how long phase waits after `KILL`.
    #[must_use]
    pub const fn kill_wait(&self) -> Duration {
        self.kill_wait
    }

    /// Returns the runner of container apps on this machine.
    fn containers(&self) -> ComposeRunner {
        let runner = ComposeRunner::new(
            self.state_dir.clone(),
            self.start_grace,
            self.labels.clone(),
        )
        .with_docker_environment(self.docker_environment.clone())
        .with_wait_notice(self.wait_notice.clone().map(Notices::new));
        #[cfg(test)]
        let runner = match &self.volume_helper_image {
            Some(image) => runner.with_helper_image(image.clone()),
            None => runner,
        };
        runner
    }

    /// Returns the engine that carries out `up`, `down` and `restart` on
    /// this machine, with `containers` as its runner of container apps.
    fn engine<'a>(&'a self, containers: &'a ComposeRunner) -> Engine<'a> {
        Engine {
            settings: Settings {
                state_dir: &self.state_dir,
                lock_wait: self.lock_wait,
                start_grace: self.start_grace,
                kill_wait: self.kill_wait,
                keeper: self.keeper.as_ref(),
                inherited: &self.inherited,
                protected: &self.protected,
                wait_notice: containers.wait_notice(),
            },
            host: &System,
            containers,
        }
    }
}
