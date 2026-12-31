//! The [`Runs`] type and its settings, with which mxv starts and stops the
//! units of a workspace's app, reports their state and reads their logs.
//! `phased` holds those verbs, which phase runs.
//!
//! phase keeps each workspace's run record and logs under its own state
//! directory, `<state>/phase`. mxv's run directory `<runs>/<workspace>/`
//! holds the lock that `up` and `down` take, the mark that a reclaim
//! stopped the workspace, and the file that says when an mxv command last
//! named it. `mxv remove` deletes the whole directory.

use std::ffi::OsString;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use phase::Phase;

use crate::host::Host;
use crate::name::WorkspaceName;
use crate::phase_plan::secrets::{KeychainPlace, SECRET_WAIT, SecretStores};
use crate::phase_plan::{CallerEnvironment, LookedUp};
use crate::ports::DEFAULT_PORT_RANGE;
use crate::store::LOCK_WAIT;
pub use activity::Toucher;
pub use lock::WorkspaceLock;
pub use note::ProcessNote;
pub use outcome::{
    DownOutcome, DownResult, ExitReason, Footprint, Kind, Needed, ProcessState, ProcessStatus,
    RenamedVolume, StillNeeded, Unstoppable,
};
pub use up_outcome::{Beside, FailedStart, UpOutcome, Waited};

mod activity;
mod lock;
mod note;
mod outcome;
mod phased;
mod port_assignment;
#[cfg(test)]
mod tests;
mod up_outcome;

pub(crate) use phased::{AI_AGENT, Forgotten};

pub use phased::{
    Access, Admission, AgentMarker, Asked, AskedUnit, AskedWrite, BeforeBuilds, BuildEnd,
    BuildStop, BuildsPassed, CommandEnd, Exec, ExecEnd, ExecTarget, GrantRepository, Granting,
    LogOutput, MiseListing, MiseTaskName, Outside, PermissionAsk, Place, PreparedTask, Routine,
    SecretAsk, SecretAsks, Starting, TaskEnd, TaskServices, TaskStart, Unapproved, Volumes,
    WriteReason,
};

/// How long `mxv down` waits after SIGTERM before it sends SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(10);

/// The directory under mxv's state directory that holds the run files of
/// each workspace's processes.
const RUNS_DIR: &str = "runs";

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

/// Returns the directory that phase keeps its own state in, below mxv's state
/// directory `state`.
#[must_use]
pub fn phase_state(state: &Path) -> PathBuf {
    state.join(PHASE_DIR)
}

/// The run files of every workspace's processes, under one directory.
///
/// A `Runs` and its clones keep the version of each service program that they
/// found, such as the host's `postgres`, until [`Runs::build`] has run a
/// build or [`Runs::with_caller`] changes the environment. mxv makes one for
/// each command. A host that runs for longer makes one for each request, so
/// that it notices a program that was upgraded.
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
    /// How long all units of a command together wait for 1Password's first
    /// answer.
    unlock_wait: Duration,
    /// The environment that mxv's `main` read, which phase's keepers and
    /// host processes receive part of.
    caller: CallerEnvironment,
    /// The host's servers that the plans found in the environment of
    /// `caller`.
    looked_up: LookedUp,
    /// The command that starts mxv's own apps, `mxv-provision` and
    /// `mxv-services`, or `None` until [`Runs::with_own_command`] names it.
    own_command: Option<Vec<String>>,
    /// The directory of the workspace records and the proxy's HTTPS address,
    /// from which plans name the proxy's routes, or `None` until
    /// [`Runs::with_proxy_urls`] names them.
    proxy_urls: Option<(PathBuf, std::net::SocketAddr)>,
    /// The stores that [`Runs::build`] reads the units' secrets from.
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
    /// What [`Runs::up`] tells of a long wait, or `None` until
    /// [`Runs::with_wait_notice`] names it.
    long_waits: Option<phased::LongWaits>,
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
            phase: Phase::new(phase_state(state)),
            grace: STOP_GRACE,
            port_range: DEFAULT_PORT_RANGE,
            lock_wait: LOCK_WAIT,
            build_wait: phased::BUILD_WAIT,
            unlock_wait: SECRET_WAIT,
            caller: CallerEnvironment::default(),
            looked_up: LookedUp::default(),
            own_command: None,
            proxy_urls: None,
            mirrors: None,
            services: None,
            long_waits: None,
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

    /// Returns the directory that [`Runs::with_mirrors`] named.
    #[must_use]
    pub fn mirrors(&self) -> Option<&Path> {
        self.mirrors.as_deref()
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

    /// Returns these run files with `wait` as how long all units of a command
    /// together wait for the first answer of 1Password, which a person may
    /// have to unlock. The default is [`SECRET_WAIT`]. A host sets
    /// [`UNLOCK_WAIT`](crate::UNLOCK_WAIT) when a person can answer at the
    /// terminal. Once 1Password answered, each unit has [`SECRET_WAIT`].
    #[must_use]
    pub const fn with_unlock_wait(mut self, wait: Duration) -> Self {
        self.unlock_wait = wait;
        self
    }

    /// Returns these run files with `tell` as what [`Runs::up`] calls once for
    /// each unit that it has waited for longer than `after`, and still waits
    /// for. `tell` receives the unit, which can be one of mxv's own apps, what
    /// `up` waits for, and how long it waits for that unit in all. A unit that
    /// no readiness check tells of gives no call, and neither does one that `up`
    /// waits for no longer than `after` in all. `tell` must not panic, and the
    /// time that it takes does not count towards the limit of any unit.
    #[must_use]
    pub const fn with_wait_notice(
        mut self,
        after: Duration,
        tell: fn(unit: &str, waited: &Waited, limit: Duration),
    ) -> Self {
        self.long_waits = Some((after, tell));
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
        // Another PATH can find other programs. A clone made before this
        // call keeps its own store.
        self.looked_up = LookedUp::default();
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
}
