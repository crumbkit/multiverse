//! The units of a workspace's app: the adapter between a manifest and the
//! phase plan that starts them, stops them, reports their state and reads
//! their logs.
//!
//! phase keeps each workspace's run record and logs under its own state
//! directory, `<state>/phase`. mxv's run directory `<runs>/<workspace>/`
//! holds the lock that `up` and `down` take, the mark that a reclaim
//! stopped the workspace, and the file that says when an mxv command last
//! named it. `mxv remove` deletes the whole directory.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use phase::Phase;

use crate::archive::PortChange;
use crate::error::Error;
use crate::host::Host;
use crate::manifest::{Manifest, Process};
use crate::name::WorkspaceName;
use crate::phase_plan::CallerEnvironment;
use crate::phase_plan::secrets::{KeychainPlace, SecretFailure, SecretStores};
use crate::ports::{self, DEFAULT_PORT_RANGE};
use crate::record::Workspace;
use crate::store::{self, LOCK_WAIT, Lock, Store};

mod phased;
#[cfg(test)]
mod tests;

pub(crate) use phased::Forgotten;

pub use phased::{
    Admission, AgentMarker, Asked, BuildEnd, BuildStop, BuildsPassed, Exec, ExecEnd, ExecTarget,
    GrantRepository, Granting, LogOutput, MiseListing, MiseTaskName, PermissionAsk, Place,
    PreparedTask, SecretAsk, TaskEnd, TaskServices, TaskStart, Volumes,
};

/// How long `mxv down` waits after SIGTERM before it sends SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(10);

/// Why mxv does not know the exit code of a process that exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExitReason {
    /// phase recorded no end for the process. Its keeper ended before it
    /// recorded how the process ended, as when something killed the keeper
    /// or the machine restarted.
    Unrecorded,
}

impl ExitReason {
    /// Returns the reason as a sentence that a row prints.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Unrecorded => {
                "the process ended while phase was not watching it, so nothing recorded its exit code"
            }
        }
    }
}

/// The state of one process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    /// The process or container runs.
    Running {
        /// The process id of a process, which is also its process group's
        /// id, or `None` for a container.
        pid: Option<u32>,
    },
    /// The process ended on its own, or something other than `mxv down`
    /// stopped it.
    Exited {
        /// Its exit code, or `None` when a signal ended a process. A
        /// container's code is the one docker reports.
        code: Option<i32>,
        /// The signal that ended a process, when the shell recorded one. The shell
        /// records a program that a signal ended as code 128 plus the
        /// signal's number, so a code from 129 to 192 reads as that signal.
        signal: Option<i32>,
        /// Why mxv does not know the exit code, or `None` when it knows it
        /// or a signal ended the process.
        reason: Option<ExitReason>,
    },
    /// docker created the container and has not started it, such as when
    /// `docker compose up` stopped between creating and starting it.
    Created,
    /// The process has not started since the last `mxv down`, or never.
    Stopped,
    /// phase started the process and it has not passed its readiness check
    /// yet, or its keeper runs and has not started it yet.
    Starting {
        /// The process id of a process, or `None` for a container or a
        /// process that its keeper has not started.
        pid: Option<u32>,
    },
    /// phase sent the stop signal and the process has not exited yet.
    Stopping {
        /// The process id of a process, or `None` for a container.
        pid: Option<u32>,
    },
    /// docker is restarting the container under its restart policy.
    Restarting,
    /// phase cannot tell what the unit is doing, such as when docker
    /// does not answer, and leaves it alone.
    Unknown {
        /// Why phase cannot tell, in a sentence.
        reason: &'static str,
    },
}

impl ProcessState {
    /// Reports whether a process in this state may run, which includes a
    /// process whose state phase cannot tell.
    #[must_use]
    pub const fn may_run(self) -> bool {
        !matches!(self, Self::Stopped | Self::Exited { .. } | Self::Created)
    }
}

/// Whether a name of the manifest is a process or a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A process that mxv starts on the host.
    Process,
    /// A container that mxv runs with docker.
    Container,
}

/// The host processes and containers of a workspace that may run, as
/// [`Runs::footprint`] finds them, whose memory a reclaim measures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Footprint {
    /// The process id of each host process, which is also its process
    /// group's id.
    pub pids: Vec<u32>,
    /// The docker id of each container.
    pub containers: Vec<String>,
}

/// One process or container of a workspace and its state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessStatus {
    /// The process's or container's name.
    pub name: String,
    /// Whether it is a process or a container.
    pub kind: Kind,
    /// Its state.
    pub state: ProcessState,
    /// The host ports it receives, by variable name.
    pub ports: BTreeMap<String, u16>,
    /// Its log file, or `None` for a container that phase runs, whose log
    /// comes from `docker logs`.
    pub log: Option<PathBuf>,
    /// Whether phase has seen the process ready since it last started:
    /// `Some(true)` once its readiness check passed, or once a process
    /// without one outlasted its start grace, and `Some(false)` while it
    /// runs and phase has not seen it ready, such as after its keeper or
    /// docker restarted it. It is `None` when it does not run.
    pub ready: Option<bool>,
    /// Whether phase runs a host process under its sandbox, as phase
    /// describes it, such as `unsandboxed (its app declares no
    /// permissions)`, or `None` for a container and for a process that
    /// phase does not run.
    pub sandbox: Option<String>,
    /// What `up` and `restart` found about the process beside its state,
    /// such as secret files that `up` rewrote or kept. Every other command
    /// leaves it empty.
    pub notes: Vec<ProcessNote>,
}

/// Something that `up` or `restart` found about a process beside its
/// state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessNote {
    /// `up` rewrote the secret files of the running container from a fresh
    /// environment, and the container kept running.
    SecretsRewritten {
        /// phase's sentence, which names the app and the process, such as
        /// `rewrote 2 secret files of db/main`.
        message: String,
    },
    /// `up` could not rewrite the secret files of the running container,
    /// so it still runs with its earlier files. The next `up` tries again.
    SecretsKept {
        /// phase's sentence, which names the app, the process and why, and
        /// holds no value.
        message: String,
    },
    /// `up` restarted a running host process because its part of the plan
    /// changed since phase started it, such as its `permissions` table, or
    /// because its run record does not say which part of the plan it
    /// started from.
    PlanChanged {
        /// phase's sentence, which names the app, the process and why, such
        /// as `restarted api/main because its part of the plan changed`.
        message: String,
    },
    /// `up` found a container running and could not check the owner of a
    /// volume it mounts, so it left the volume as it was. The next `up`
    /// checks again.
    VolumeOwnerUnchecked {
        /// phase's sentence, which names the app and why.
        message: String,
    },
    /// `up` or `restart` left a provided variable of the process's starmap
    /// file unset, because the variable is optional and its bind names a
    /// checkout that the workspace does not have.
    ProvidedSkipped {
        /// The variable, such as `CATALOGUE_URL`.
        variable: String,
        /// The checkout that the bind names, such as `catalogue`.
        checkout: String,
        /// mxv's sentence, which names the variable and the checkout.
        message: String,
    },
    /// `up` or `restart` gave a secret variable its default or left it
    /// unset, because its secret could not be read, or ignored the source
    /// table that names it, because the starmap file keeps no secret there.
    SecretDefaulted {
        /// The variable, such as `CLIENT_SECRET`.
        variable: String,
        /// mxv's sentence, which names the variable, the store or the
        /// reference, and why, and holds no value.
        message: String,
    },
    /// `up` or `restart` started a sandboxed process whose starmap file
    /// binds a provider that the workspace manifest marks as deployed,
    /// and the sandbox lets it reach no host off the machine, so its calls
    /// to the provider fail until phase's allowlist proxy exists.
    DeployedUnreachable {
        /// The host of the deployed provider's URL, such as
        /// `auth.staging.acme.example`.
        host: String,
        /// mxv's sentence, which names the unit and the host.
        message: String,
    },
    /// `up` or `restart` did not start the unit, because a unit it
    /// depends on did not start for want of a secret.
    NotStarted {
        /// The unit it depends on, which did not start.
        needs: String,
        /// mxv's sentence, which names that unit.
        message: String,
    },
    /// `up` or `restart` started the unit, then failed or was cancelled,
    /// and could not stop the unit again, so it may still run until
    /// `mxv down` stops it.
    NotStopped {
        /// The unit.
        unit: String,
        /// mxv's sentence, which names the unit, phase's reason and the
        /// command that stops it.
        message: String,
    },
}

impl ProcessNote {
    /// Returns the note's sentence, which phase writes for each note but
    /// [`ProcessNote::ProvidedSkipped`] and
    /// [`ProcessNote::DeployedUnreachable`], whose sentences mxv writes.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::SecretsRewritten { message }
            | Self::SecretsKept { message }
            | Self::PlanChanged { message }
            | Self::VolumeOwnerUnchecked { message }
            | Self::ProvidedSkipped { message, .. }
            | Self::SecretDefaulted { message, .. }
            | Self::DeployedUnreachable { message, .. }
            | Self::NotStarted { message, .. }
            | Self::NotStopped { message, .. } => message,
        }
    }

    /// Reports whether the note is a warning, which says that something
    /// did not happen as asked.
    #[must_use]
    pub const fn is_warning(&self) -> bool {
        matches!(
            self,
            Self::SecretsKept { .. }
                | Self::VolumeOwnerUnchecked { .. }
                | Self::SecretDefaulted { .. }
                | Self::DeployedUnreachable { .. }
                | Self::NotStarted { .. }
                | Self::NotStopped { .. }
        )
    }
}

/// A volume of a container of a workspace's one checkout that holds data
/// under its name without a prefix, which adding a second checkout would
/// leave behind, because the container then mounts the volume under its
/// prefixed name. [`Runs::renamed_volumes`] returns them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RenamedVolume {
    /// The volume's name in the checkout's `mxv.toml`, such as `data`.
    pub volume: String,
    /// The docker volume that holds the data now.
    pub old: String,
    /// The docker volume that phase mounts once the workspace has several
    /// checkouts.
    pub new: String,
    /// The labels, as `name=value`, that the new volume needs, so that a
    /// volume created with them is the one phase mounts.
    pub labels: Vec<String>,
}

/// The outcome of [`Runs::up`].
#[derive(Debug)]
pub enum UpOutcome {
    /// Every selected process runs. It holds the selected processes in the
    /// order they started.
    Up(Vec<ProcessStatus>),
    /// Every selected process runs but those that `withheld` names, which
    /// did not start for want of a secret, and those that depend on them,
    /// whose statuses say so in a note. phase started nothing of the
    /// withheld units, and every other unit started as `Up` would have.
    Withheld {
        /// The processes that started, in the order they started, and the
        /// ones that depend on a withheld unit.
        statuses: Vec<ProcessStatus>,
        /// Each unit that did not start, with the secret that kept it.
        withheld: Vec<SecretFailure>,
    },
    /// The manifest declares no process with the name.
    UnknownProcess(String),
    /// Something outside the workspace holds a port that a process
    /// receives, so the process did not start.
    PortTaken {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The processes of the workspace whose process groups still have
        /// members and may hold the port, such as children that an exited
        /// process left behind. Empty when no group of the workspace lives,
        /// so a program outside the workspace holds the port.
        holders: Vec<String>,
    },
    /// A process exited before it was ready, or within the grace of a
    /// process without a readiness check.
    Exited {
        /// The process.
        process: String,
        /// Its exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The signal that ended it, or `None`.
        signal: Option<i32>,
        /// Its log file, or `None` for a container that phase runs, whose
        /// log comes from `docker logs`.
        log: Option<PathBuf>,
    },
    /// The readiness port of a process accepted a connection, and no member
    /// of the process's group listens on it, so another program answered
    /// and `up` stopped the process.
    ForeignListener {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The process that holds the port, or `None` when it is one whose
        /// descriptors mxv may not read.
        pid: Option<u32>,
        /// The process's log file, or `None` for a container that phase
        /// runs.
        log: Option<PathBuf>,
    },
    /// The listen port answered, and the process that holds it descends
    /// from the process's shell but left the process group, as a daemon
    /// that starts a session of its own does. `mxv down` could not stop
    /// it, so `up` stopped it with the process.
    DetachedListener {
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The descendant that holds the port, which `up` sent SIGKILL.
        pid: u32,
        /// The process's log file, or `None` for a container that phase
        /// runs.
        log: Option<PathBuf>,
    },
    /// A process ran past its readiness timeout before its readiness check
    /// passed, so `up` stopped it.
    NotReady {
        /// The process.
        process: String,
        /// What `up` waited for.
        waited: Waited,
        /// The timeout it missed.
        timeout: Duration,
        /// Its log file, or `None` for a container that phase runs, whose
        /// log comes from `docker logs`.
        log: Option<PathBuf>,
    },
    /// phase cannot run the manifest.
    Unrunnable(crate::phase_plan::Unrunnable),
    /// phase found a process group of a unit that an earlier stop left,
    /// which it could not stop or could not prove its own, so it started
    /// nothing more. `up` stopped what it had started.
    Left {
        /// The unit and its group.
        unstoppable: Unstoppable,
        /// The units that `up` did not reach, in phase's order.
        not_started: Vec<String>,
    },
}

/// What a readiness check that did not pass waited for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Waited {
    /// A connection to a port.
    Port {
        /// The readiness port's name.
        port: String,
        /// The host port.
        number: u16,
    },
    /// A log line that matches a pattern.
    Log {
        /// The pattern.
        pattern: String,
    },
}

/// The outcome of [`Runs::down`].
#[derive(Debug)]
pub enum DownOutcome {
    /// One result for each selected process, in the reverse of their start
    /// order.
    Down(Vec<DownResult>),
    /// Neither the manifest nor a run record knows a process with the
    /// name.
    UnknownProcess(String),
}

/// What [`Runs::down`] did to one selected unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownResult {
    /// The unit stopped, or was not running.
    Stopped(ProcessStatus),
    /// The unit's process group outlived SIGKILL, or `down` could not prove
    /// it its own.
    Unstoppable(Unstoppable),
    /// `down` kept the unit running, because a running unit that `down`
    /// does not stop depends on it.
    StillNeeded(StillNeeded),
}

/// Whether [`Runs::down`] keeps a named unit that a running unit outside the
/// stopped set depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needed {
    /// Keep it, and report it as [`DownResult::StillNeeded`]. `mxv down`
    /// passes it.
    Keep,
    /// Stop it anyway, as a restart, a removal and a reclaim do.
    Stop,
}

/// A unit that `down` kept running, and the running units that need it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StillNeeded {
    /// The unit.
    pub unit: String,
    /// The running units outside the stopped set that depend on it,
    /// directly or through other units, in name order.
    pub by: Vec<String>,
    /// Those of `by` whose state phase cannot tell, which `down` counts as
    /// running.
    pub unknown: Vec<String>,
}

/// A process whose group outlived SIGKILL and phase's kill wait, or whose
/// group `down` left alone because it could not prove the group its own.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unstoppable {
    /// The process.
    pub process: String,
    /// Its process group's id.
    pub pid: u32,
    /// Whether `down` left the group without signalling it, because the
    /// process that led it has ended and nothing proves that the members
    /// left in the group are the ones `up` started.
    pub unverified: bool,
}

/// The directory under mxv's state directory that holds the run files of
/// each workspace's processes.
const RUNS_DIR: &str = "runs";

/// The file in a workspace's run directory whose modification time is when
/// an mxv command last named the workspace. Its name starts with `.`, so it
/// is never read as a run record.
const TOUCHED_FILE: &str = ".touched";

/// The lock file in a workspace's run directory that an mxv before the
/// directory [`LOCKS_DIR`] took. This mxv never opens it, and
/// [`Runs::forget`] deletes it with the run directory.
const LEGACY_LOCK_FILE: &str = ".lock";

/// The directory under mxv's state directory that holds the lock file
/// `<name>.lock` of each workspace, which [`Runs::lock`] takes. No code
/// deletes, renames or truncates this directory or a file in it, so a
/// command that deletes a workspace's run directory while it holds the
/// lock still holds it, and a second command waits on the same file.
const LOCKS_DIR: &str = "locks";

/// The directory under mxv's state directory that phase keeps its own state
/// in. Phase keeps each workspace's run record at
/// `<PHASE_DIR>/runs/<workspace-id>.json`, apart from mxv's records.
const PHASE_DIR: &str = "phase";

/// The keeper that [`Runs::keep_touched`] starts, which touches a
/// workspace until it is dropped.
#[derive(Debug)]
pub struct Toucher {
    /// Dropping it tells the thread to stop.
    stop: Option<mpsc::Sender<()>>,
    /// The thread that touches the workspace.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Toucher {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The run files of every workspace's processes, under one directory.
#[derive(Clone, Debug)]
pub struct Runs {
    /// The directory that holds one directory for each workspace.
    dir: PathBuf,
    /// The directory that holds one lock file for each workspace.
    locks: PathBuf,
    /// The phase whose state directory is `<mxv state>/phase`.
    phase: Phase,
    /// The host whose names the runs use: its manifest file and reserved
    /// unit prefix, its docker labels and its proxy domain.
    host: Host,
    /// How long [`Runs::down`] waits after SIGTERM.
    grace: Duration,
    /// The host ports that [`Runs::up`] allocates from.
    port_range: RangeInclusive<u16>,
    /// How long [`Runs::lock`] and port allocation wait for a lock that
    /// another command holds.
    lock_wait: Duration,
    /// How long [`Runs::build`] lets a command's builds run, from the
    /// moment they are admitted.
    build_wait: Duration,
    /// The environment that mxv's `main` read, which phase's keepers and
    /// host processes receive part of.
    caller: CallerEnvironment,
    /// The command that starts mxv's own apps, `mxv-provision` and
    /// `mxv-services`, or `None` until [`Runs::with_own_command`] names it.
    own_command: Option<Vec<String>>,
    /// The directory of the workspace records and the proxy's HTTPS address,
    /// from which plans name the proxy's routes, or `None` until
    /// [`Runs::with_proxy_urls`] names them.
    proxy_urls: Option<(PathBuf, std::net::SocketAddr)>,
    /// The stores that [`Runs::up`] reads the units' secrets from.
    stores: SecretStores,
    /// The Keychain that keeps the workspaces' generated values and saved
    /// secrets, which [`Runs::with_keychain`] names.
    keychain: KeychainPlace,
    /// The directory of the bare mirrors that the checkouts' clones borrow
    /// from, below which a mirror's path is its origin's key, or `None`
    /// until [`Runs::with_mirrors`] names it.
    mirrors: Option<PathBuf>,
    /// The directory that holds each workspace's service data under its
    /// stable id, or `None` until [`Runs::with_services`] names it.
    services: Option<PathBuf>,
}

impl Runs {
    /// Returns the run files under mxv's state directory `state`, such as
    /// `~/.local/state/mxv`, which stop processes with a grace of
    /// [`STOP_GRACE`] and allocate ports from [`DEFAULT_PORT_RANGE`]. The
    /// run files live in `<state>/runs`, the workspace locks in
    /// `<state>/locks`, and phase keeps its state in `<state>/phase`.
    #[must_use]
    pub fn new(state: &Path) -> Self {
        Self {
            dir: state.join(RUNS_DIR),
            locks: state.join(LOCKS_DIR),
            phase: Phase::new(state.join(PHASE_DIR)),
            grace: STOP_GRACE,
            port_range: DEFAULT_PORT_RANGE,
            lock_wait: LOCK_WAIT,
            build_wait: phased::BUILD_WAIT,
            caller: CallerEnvironment::default(),
            own_command: None,
            proxy_urls: None,
            mirrors: None,
            services: None,
            host: Host::mxv(),
            stores: SecretStores::system(KeychainPlace::Login),
            keychain: KeychainPlace::Login,
        }
    }

    /// Returns these run files with `place` as the Keychain that keeps the
    /// workspaces' generated values and saved secrets: the login Keychain,
    /// which is the default, or a directory that a test names in its place
    /// so that it never touches the login Keychain. Only tests may call it:
    /// mxv calls it only in a debug build whose environment sets
    /// `MXV_TEST_KEYCHAIN`. It is hidden from the documentation and outside
    /// the semver promise.
    #[doc(hidden)]
    #[must_use]
    pub fn with_keychain(mut self, place: KeychainPlace) -> Self {
        self.stores = SecretStores::system(place.clone());
        self.keychain = place;
        self
    }

    /// Returns the Keychain that keeps the workspaces' generated values and
    /// saved secrets.
    #[must_use]
    pub const fn keychain(&self) -> &KeychainPlace {
        &self.keychain
    }

    /// Returns these run files with `host`'s names: each workspace's
    /// manifest is read from `host`'s manifest file with `host`'s reserved
    /// unit prefix, phase labels the docker objects it creates, finds and
    /// removes under `host`'s label prefix, and the proxy's names of a
    /// workspace lie below `host`'s domain. Without it the runs use
    /// [`Host::mxv`].
    #[must_use]
    pub fn with_host(mut self, host: Host) -> Self {
        self.phase = self.phase.with_labels(host.labels().clone());
        self.host = host;
        self
    }

    /// Returns these run files with `dir` as the directory of the bare
    /// mirrors that the workspaces' clones borrow from. A provided bind
    /// that names a need finds the checkout of the need's repository by
    /// the key of its mirror below `dir`, so without it only a worktree
    /// checkout, matched by its folder, satisfies a need.
    #[must_use]
    pub fn with_mirrors(mut self, dir: PathBuf) -> Self {
        self.mirrors = Some(dir);
        self
    }

    /// Returns these run files with `dir`, such as
    /// `$XDG_DATA_HOME/mxv/services`, as the directory of the workspaces'
    /// service data, which holds each workspace's PostgreSQL cluster and
    /// secret under its stable id. Without it a plan gives no password.
    #[must_use]
    pub fn with_services(mut self, dir: PathBuf) -> Self {
        self.services = Some(dir);
        self
    }

    /// Returns these run files with `records`, the directory of the
    /// workspace records, and `https`, the proxy's HTTPS address, from which
    /// each plan names the proxy's routes in the `MXV_DOMAIN`, `MXV_HOST_*`
    /// and `MXV_URL_*` variables of host processes and tasks.
    #[must_use]
    pub fn with_proxy_urls(mut self, records: PathBuf, https: std::net::SocketAddr) -> Self {
        self.proxy_urls = Some((records, https));
        self
    }

    /// Returns these run files with `program`, followed by the words of
    /// `leading`, as the command that starts mxv's own apps, such as mxv
    /// itself and `phase`. The app `mxv-provision`, which creates the
    /// resources of a workspace's services, adds `provision` and the
    /// resources as one argument. The app `mxv-services`, which serves the
    /// services, adds `services` and a `<kind>=<port>` argument for each
    /// kind it serves. `up` cannot start a manifest with services until
    /// the command is named.
    #[must_use]
    pub fn with_own_command(mut self, program: &Path, leading: &[&str]) -> Self {
        let mut command = vec![program.to_string_lossy().into_owned()];
        command.extend(leading.iter().map(|word| (*word).to_owned()));
        self.own_command = Some(command);
        self
    }

    /// Returns these run files with `wait` as how long [`Runs::build`]
    /// lets a command's builds run. Only a test shortens it.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_build_wait(mut self, wait: Duration) -> Self {
        self.build_wait = wait;
        self
    }

    /// Returns these run files with `program`, followed by the words of
    /// `leading`, as the program that runs phase's keepers, such as mxv
    /// itself and `phase keep`. `up` cannot start a host process until a
    /// keeper is named.
    #[must_use]
    pub fn with_keeper(mut self, program: PathBuf, leading: Vec<OsString>) -> Self {
        self.phase = self.phase.with_keeper(program, leading);
        self
    }

    /// Returns these run files with `caller` as the environment that mxv's
    /// `main` read. phase's keepers receive its `PATH` and `HOME`, host
    /// processes receive its variables of [`PASSED_THROUGH`], and phase's
    /// `docker exec`, which writes a container's secret file, receives
    /// its `PATH`, `HOME` and `DOCKER_` variables.
    ///
    /// [`PASSED_THROUGH`]: crate::PASSED_THROUGH
    #[must_use]
    pub fn with_caller(mut self, caller: CallerEnvironment) -> Self {
        self.phase = self
            .phase
            .with_inherited(caller.inherited())
            .with_docker_environment(caller.docker_environment());
        self.caller = caller;
        self
    }

    /// Returns these run files with `protected` as the paths that phase's
    /// sandboxed apps may never read or write, such as mxv's state
    /// directory and its mirrors.
    #[must_use]
    pub fn with_protected(mut self, protected: Vec<PathBuf>) -> Self {
        self.phase = self.phase.with_protected(protected);
        self
    }

    /// Returns the phase that these run files use. It is public only so
    /// that a test can start a plan that mxv's manifest cannot write yet,
    /// such as an app whose permissions name secrets.
    #[doc(hidden)]
    #[must_use]
    pub const fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Returns these run files with `wait` as how long a lock waits for
    /// another command to release it.
    #[must_use]
    pub fn with_lock_wait(mut self, wait: Duration) -> Self {
        self.lock_wait = wait;
        self.phase = self.phase.with_lock_wait(wait);
        self
    }

    /// Takes the lock of the workspace `name`, which [`Runs::up`] and
    /// [`Runs::down`] require, so two commands never start or stop one
    /// workspace's app at once. The lock is an exclusive `flock` on
    /// `<state>/locks/<name>.lock`, and it is released when the returned
    /// [`WorkspaceLock`] drops. Locking creates nothing under `<state>/runs`.
    ///
    /// The lock file lies outside the workspace's run directory, which
    /// [`Runs::forget`] deletes, so the lock stays held through that
    /// deletion. No code deletes, renames or truncates a file under
    /// `<state>/locks`; a change that does would let two commands hold
    /// the lock of one name together.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for
    /// longer than the lock wait, which is [`LOCK_WAIT`] by default, and
    /// [`Error::Unwritable`] when the lock file cannot be opened.
    pub fn lock(&self, name: &WorkspaceName) -> Result<WorkspaceLock, Error> {
        let path = self.locks.join(format!("{name}.lock"));
        Ok(WorkspaceLock {
            name: name.clone(),
            _lock: store::lock(&path, self.lock_wait)?,
        })
    }

    /// Records that an mxv command named the workspace `name` now, as the
    /// modification time of the file `<runs>/<name>/.touched`.
    /// [`Runs::touched`] reads it back.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the file cannot be written.
    pub fn touch(&self, name: &WorkspaceName) -> Result<(), Error> {
        store::touch_file(&self.workspace_dir(name).join(TOUCHED_FILE))
    }

    /// Touches the workspace `name` now and again every `every` until the
    /// returned [`Toucher`] is dropped, for a command that runs as long as
    /// a person uses it, such as `mxv exec` or `mxv logs --follow`. A touch
    /// that cannot be written is skipped, as for [`Runs::touch`].
    #[must_use]
    pub fn keep_touched(&self, name: &WorkspaceName, every: Duration) -> Toucher {
        let _ = self.touch(name);
        let (stop, stopped) = mpsc::channel::<()>();
        let runs = self.clone();
        let name = name.clone();
        // A keeper that cannot start leaves the workspace touched once, at
        // the start of the command.
        let thread = std::thread::Builder::new()
            .name("mxv-touch".to_owned())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                    let _ = runs.touch(&name);
                }
            })
            .ok();
        Toucher {
            stop: Some(stop),
            thread,
        }
    }

    /// Returns when an mxv command last named the workspace `name`, as
    /// [`Runs::touch`] recorded it, or `None` when none has since the
    /// workspace's run files were deleted.
    #[must_use]
    pub fn touched(&self, name: &WorkspaceName) -> Option<SystemTime> {
        fs::metadata(self.workspace_dir(name).join(TOUCHED_FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
    }

    /// Returns these run files with `range` as the host ports that
    /// [`Runs::up`] allocates from.
    #[must_use]
    pub const fn with_port_range(mut self, range: RangeInclusive<u16>) -> Self {
        self.port_range = range;
        self
    }

    /// Returns these run files with `grace` as the wait between SIGTERM
    /// and SIGKILL.
    #[must_use]
    pub const fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// Returns the directory of the workspace `name`'s run files.
    #[must_use]
    pub fn workspace_dir(&self, name: &WorkspaceName) -> PathBuf {
        self.dir.join(name.as_str())
    }

    /// Allocates a host port of the port range for each port of `manifest`
    /// that `workspace` does not hold, avoiding `avoid` and the ports that
    /// other workspaces in `store` hold, drops the ports of names that
    /// `manifest` no longer declares, and writes the record when it changed
    /// one. With `held`, which says that a process phase started may still
    /// run, it drops no port, because phase does not say which ports a
    /// running process received. It holds the lock `<runs>/.ports.lock` while it reads the other
    /// records and writes this one, so two workspaces that allocate at once
    /// never take the same port.
    fn assign_ports(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        avoid: &BTreeSet<u16>,
        held: bool,
    ) -> Result<(), Error> {
        // The ledger holds the manifest's ports and the port of each
        // backend of its services.
        let ledger = manifest.ledger_ports();
        // A port that the manifest no longer names stays while a process
        // that received it still runs, so the old listener keeps its port
        // until `down`.
        let mut live = BTreeSet::new();
        if held {
            live.extend(workspace.ports.values().copied());
        }
        let before = workspace.ports.len();
        workspace
            .ports
            .retain(|port, number| ledger.contains(port) || live.contains(number));
        let dropped = workspace.ports.len() != before;
        if ledger.iter().all(|port| workspace.ports.contains_key(port)) {
            return if dropped {
                store.update(workspace)
            } else {
                Ok(())
            };
        }
        let _lock = store::lock(&self.dir.join(".ports.lock"), self.lock_wait)?;
        let mut reserved: BTreeSet<u16> = store
            .list()?
            .workspaces
            .iter()
            .filter(|other| other.name != workspace.name)
            .flat_map(|other| other.ports.values().copied())
            .collect();
        reserved.extend(workspace.ports.values().copied());
        reserved.extend(avoid);
        for port in &ledger {
            if !workspace.ports.contains_key(port) {
                let number = ports::allocate(&self.port_range, &reserved)?;
                reserved.insert(number);
                workspace.ports.insert(port.clone(), number);
            }
        }
        store.update(workspace)
    }

    /// Keeps each host port of `workspace`, a workspace that a restore
    /// rebuilt, that is still free and that no other workspace in `store`
    /// holds, replaces any other from the port range, as [`Runs::up`]
    /// assigns a port, and returns what changed. It calls `write` to write
    /// the record while it holds the lock of the ports, so no other
    /// workspace takes one of them first, and returns `None` when `write`
    /// reports that the record could not be written.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::list`], [`Error::Busy`],
    /// [`Error::NoFreePort`] and the errors of `write`.
    pub(crate) fn restored_ports(
        &self,
        workspace: &mut Workspace,
        store: &Store,
        write: impl FnOnce(&mut Workspace, &Store) -> Result<bool, Error>,
    ) -> Result<Option<Vec<PortChange>>, Error> {
        let _lock = store::lock(&self.dir.join(".ports.lock"), self.lock_wait)?;
        let changes = self.taken_ports(workspace, store)?;
        Ok(write(workspace, store)?.then_some(changes))
    }

    /// Replaces each port of `workspace` that another workspace in `store`
    /// holds or that something else has taken, and returns what changed.
    fn taken_ports(
        &self,
        workspace: &mut Workspace,
        store: &Store,
    ) -> Result<Vec<PortChange>, Error> {
        let mut reserved: BTreeSet<u16> = store
            .list()?
            .workspaces
            .iter()
            .filter(|other| other.name != workspace.name)
            .flat_map(|other| other.ports.values().copied())
            .collect();
        let held: BTreeSet<u16> = workspace.ports.values().copied().collect();
        let mut changes = Vec::new();
        for (name, number) in &mut workspace.ports {
            if !reserved.contains(number) && !ports::is_taken(*number) {
                continue;
            }
            let mut avoid = reserved.clone();
            avoid.extend(held.iter().copied());
            let replacement = ports::allocate(&self.port_range, &avoid)?;
            reserved.insert(replacement);
            changes.push(PortChange::new(name.clone(), *number, replacement));
            *number = replacement;
        }
        Ok(changes)
    }

    /// Returns which ports a restore of `workspace` would change, and
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::list`] and [`Error::NoFreePort`].
    pub fn planned_ports(
        &self,
        workspace: &Workspace,
        store: &Store,
    ) -> Result<Vec<PortChange>, Error> {
        let mut copy = workspace.clone();
        self.taken_ports(&mut copy, store)
    }

    /// Gives `workspace` new host ports for the ports `names` of
    /// `manifest`, or for every port when `names` is empty, each different
    /// from the port it held, and writes the record. The caller checks
    /// that no process of the workspace runs.
    ///
    /// # Errors
    ///
    /// Returns `Ok(Err(name))` for the first name that `manifest` does not
    /// declare, [`Error::WrongLock`] when `lock` is not the lock of
    /// `workspace`, and the errors of [`Store::update`], [`Error::Busy`]
    /// and [`Error::NoFreePort`].
    pub fn reset_ports(
        &self,
        lock: &WorkspaceLock,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Result<(), String>, Error> {
        lock.check(&workspace.name)?;
        let ledger = manifest.ledger_ports();
        if let Some(unknown) = names.iter().find(|name| !ledger.contains(name)) {
            return Ok(Err(unknown.clone()));
        }
        let mut old = BTreeSet::new();
        for port in &ledger {
            if (names.is_empty() || names.contains(port))
                && let Some(number) = workspace.ports.remove(port)
            {
                old.insert(number);
            }
        }
        self.assign_ports(store, workspace, manifest, &old, false)?;
        Ok(Ok(()))
    }
}

/// The lock of one workspace, which [`Runs::lock`] takes. It remembers the
/// workspace's name, so a method that acts on a workspace can refuse the
/// lock of another with [`Error::WrongLock`]. The operating system
/// releases the lock when this value drops.
#[derive(Debug)]
#[must_use = "the lock is released when it drops"]
pub struct WorkspaceLock {
    /// The name of the workspace that the lock holds.
    name: WorkspaceName,
    /// The held lock of the workspace's lock file.
    _lock: Lock,
}

impl WorkspaceLock {
    /// Returns the name of the workspace that the lock holds.
    #[must_use]
    pub const fn name(&self) -> &WorkspaceName {
        &self.name
    }

    /// Checks that the lock is the lock of the workspace `acted_on`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock holds another workspace.
    pub fn check(&self, acted_on: &WorkspaceName) -> Result<(), Error> {
        if &self.name == acted_on {
            Ok(())
        } else {
            Err(Error::WrongLock {
                locked: self.name.clone(),
                acted_on: acted_on.clone(),
            })
        }
    }
}

/// Returns the host ports that `declared` receives in `workspace`: those
/// of its `ports` by variable name, and those that its `env` values name
/// as `port.<name>`, such as `port.api` for `{port.api}`. A port that the
/// workspace does not hold yet is left out. Only the variables of `ports`
/// are in the process's environment.
fn received(workspace: &Workspace, declared: &Process) -> BTreeMap<String, u16> {
    let placeholders = declared
        .env
        .values()
        .flat_map(|value| value.ports())
        .map(|port| (format!("port.{port}"), port));
    declared
        .ports
        .iter()
        .map(|(variable, port)| (variable.clone(), port.as_str()))
        .chain(placeholders)
        .filter_map(|(key, port)| workspace.ports.get(port).map(|number| (key, *number)))
        .collect()
}
