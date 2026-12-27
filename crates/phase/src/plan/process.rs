//! The plan of one process of an app, and what an app's processes may do
//! inside the sandbox.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::DEFAULT_READY_TIMEOUT;
use super::probe::Probe;
use super::process_file::ProcessFile;
use super::restart::{Restart, Stop};
use crate::name::{PortName, ProcessName, VolumeName};

/// Whether a process keeps running or runs to completion.
///
/// In JSON a process writes its kind as `"kind": "long-running"` or
/// `"kind": "oneshot"`, and a oneshot writes `"once"` beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcessKind {
    /// The process runs until phase stops it, and its probe says when it is
    /// ready.
    #[default]
    LongRunning,
    /// The process runs to completion, such as a migration. It is ready when
    /// it exits with status 0, and the processes that depend on it wait for
    /// that.
    #[non_exhaustive]
    Oneshot {
        /// Whether the process runs only until it has completed once.
        /// With `once`, a later `up` leaves alone a oneshot whose run
        /// record holds its completion from the same part of the plan.
        /// Without it, an `up` runs the oneshot again unless the oneshot's
        /// completion is from the same part of the plan, every other
        /// process of its app is already running, and every app that its
        /// app depends on was already running. `down` forgets the
        /// completion, and `restart` runs the oneshot again either way.
        once: bool,
    },
}

impl ProcessKind {
    /// Returns the kind of a process that runs to completion, only on the
    /// first `up` when `once` is true.
    #[must_use]
    pub const fn oneshot(once: bool) -> Self {
        Self::Oneshot { once }
    }
}

/// One process of an app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ProcessFile", into = "ProcessFile")]
#[non_exhaustive]
pub struct ProcessPlan {
    /// The process's name, which is unique within the app.
    pub name: ProcessName,
    /// Whether the process keeps running or runs to completion.
    pub kind: ProcessKind,
    /// The command, as separate values that no shell reads. For a host
    /// process it is the program and its arguments, such as `npm run dev`,
    /// and `{program}` stands for the app's program, which a release or a
    /// checkout with a build supplies. It is not empty. For a container
    /// process it replaces the image's command, and an empty command keeps
    /// the image's.
    pub run: Vec<String>,
    /// The processes of the same app that must be ready, or for a oneshot
    /// must have completed, before this one starts.
    pub depends: Vec<ProcessName>,
    /// The directory the process starts in, relative to the app's checkout
    /// or release directory, or `None` for that directory itself. It never
    /// leaves that directory.
    pub cwd: Option<PathBuf>,
    /// The names of the variables the process receives. The plan holds no
    /// value: the [`EnvironmentSource`](crate::EnvironmentSource) supplies
    /// every value, literal or secret. A host process also inherits `PATH`
    /// and `HOME` from the program that calls phase, and no other variable
    /// of its environment, so the source supplies any other inherited
    /// variable the app relies on, such as `LANG`.
    pub env: BTreeSet<String>,
    /// The names in `env` that the process may receive without a value,
    /// such as `LANG` when the caller's shell may not set it. When the
    /// [`EnvironmentSource`](crate::EnvironmentSource) resolves such a
    /// variable to absent, by leaving it out of
    /// [`AppliedEnvironment::names`](crate::AppliedEnvironment::names), a
    /// host process starts with the variable unset, and a container
    /// process's service leaves the variable out, so the container does
    /// not receive an empty string. An optional secret that is absent gets
    /// no file, and phase's wrapper does not wait for one. A variable that
    /// this set does not name is required, and the source fails for it
    /// with an [`EnvironmentError`](crate::EnvironmentError) when it has no
    /// value, and phase refuses an environment that lacks it in the same
    /// way. Each name is also in `env`, and the plan holds no value. In
    /// JSON it is `"optional_env"`, left out when it is empty.
    pub optional_env: BTreeSet<String>,
    /// The names in `env` whose values phase compares for a long-running
    /// host process: when one changed since phase started the process, the
    /// next `up` restarts it. phase records a keyed digest of the values
    /// and no value. The host program names only variables that hold no
    /// secret, and none whose value depends on the shell that runs `up`,
    /// because every variable that it leaves out can change without a
    /// restart. A name that the app's permissions name as a secret is
    /// refused. phase asks
    /// [`EnvironmentSource::resolve_compared`](crate::EnvironmentSource::resolve_compared)
    /// for the values. It ignores the names of a oneshot and of a container
    /// process, whose values it compares by a rule of its own.
    ///
    /// The plan's JSON form and its digests leave the names out, so naming
    /// a variable here restarts no process by itself and runs no oneshot
    /// again. A plan read back from JSON therefore compares no value.
    pub compared: BTreeSet<String>,
    /// Values that a run of the process depends on and that neither its
    /// command nor its other fields hold, such as the version of the server
    /// it runs or the database index that a variable of it names, by a name
    /// of the caller's choosing. phase passes them to no process. They are
    /// part of the process's part of the plan, so a new value restarts a
    /// running process at the next `up`. They are not secret: the plan
    /// holds them as they are. In JSON it is `"inputs"`, left out when it
    /// is empty.
    pub inputs: BTreeMap<String, String>,
    /// The app port the process listens on, or `None`.
    pub port: Option<PortName>,
    /// For a container process, the port inside the container that each of
    /// the app's named ports publishes on 127.0.0.1. A host process leaves
    /// it empty.
    pub publish: BTreeMap<PortName, NonZeroU16>,
    /// For a container process, the workspace's volumes it mounts, each at
    /// an absolute path inside the container, such as a database's data. A
    /// host process leaves it empty.
    pub volumes: BTreeMap<VolumeName, PathBuf>,
    /// The check that tells phase the process is ready, or `None` when the
    /// process is ready as soon as it starts. A oneshot process has none.
    pub ready: Option<Probe>,
    /// How long phase waits for the process to become ready, or for a
    /// oneshot to complete, before the start fails. It is more than zero
    /// and at most [`MOST_READY_TIMEOUT`](super::MOST_READY_TIMEOUT).
    pub ready_timeout: Duration,
    /// When phase restarts the process.
    pub restart: Restart,
    /// How phase stops the process.
    pub stop: Stop,
    /// How a container process receives the variables that its app's
    /// permissions name as secrets. A host process keeps the default,
    /// [`SecretDelivery::File`], and receives its secrets in its keeper's
    /// environment.
    pub secret_delivery: SecretDelivery,
    /// For a container process that receives its secrets as files, the
    /// owner of the files as a numeric `uid:gid`, such as `999:999`. It is
    /// the user that the app reads its secrets as, which an image that
    /// starts as root and then switches to another user needs. `None` makes
    /// the files belong to the app's run-as user, or else to the image's
    /// own user, and phase refuses a process whose files would then belong
    /// to root. A host process leaves it `None`.
    pub secret_owner: Option<String>,
}

/// How a container process receives its secrets.
///
/// In JSON it is `"secret_delivery": "file"` or `"secret_delivery":
/// "env"`, and a process that omits it receives its secrets as files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum SecretDelivery {
    /// phase writes each secret to `/run/secrets/<NAME>`, a file in a
    /// memory-only directory of the container, and starts the process
    /// through phase's entrypoint wrapper, which waits for the files. No
    /// value reaches the container's environment, `docker inspect` or the
    /// compose file.
    #[default]
    File,
    /// The process receives each secret as an environment variable, through
    /// the same private reference on its `docker compose up` child as a
    /// variable that is not secret. It is for an image that can read a
    /// secret only from its environment. `docker inspect` and every process
    /// in the container can then read the value, a new value means a new
    /// container, and Compose hashes the value, unsalted, into the
    /// container's `com.docker.compose.config-hash` label, so anyone who
    /// can read the container's labels can test a guess of a low-entropy
    /// value against that label.
    Env,
}

impl SecretDelivery {
    /// Reports whether this is the default, [`SecretDelivery::File`].
    #[must_use]
    pub const fn is_file(&self) -> bool {
        matches!(self, Self::File)
    }
}

impl ProcessPlan {
    /// Returns the names of the variables that the process receives and
    /// does not mark optional, in name order.
    pub(crate) fn required_env(&self) -> impl Iterator<Item = &String> {
        self.env
            .iter()
            .filter(|name| !self.optional_env.contains(*name))
    }

    /// Returns a long-running process named `name` that runs `run` in its
    /// app's directory, with no dependencies, variables, ports, volumes or
    /// probe, no optional or compared variables, and a ready timeout of
    /// [`DEFAULT_READY_TIMEOUT`], which is
    /// never restarted and stops with the default [`Stop`].
    #[must_use]
    pub fn new(name: ProcessName, run: Vec<String>) -> Self {
        Self {
            name,
            kind: ProcessKind::LongRunning,
            run,
            depends: Vec::new(),
            cwd: None,
            env: BTreeSet::new(),
            optional_env: BTreeSet::new(),
            compared: BTreeSet::new(),
            inputs: BTreeMap::new(),
            port: None,
            publish: BTreeMap::new(),
            volumes: BTreeMap::new(),
            ready: None,
            ready_timeout: DEFAULT_READY_TIMEOUT,
            restart: Restart::No,
            stop: Stop::default(),
            secret_delivery: SecretDelivery::File,
            secret_owner: None,
        }
    }
}

/// What an app's processes may do inside the sandbox. phase compares these
/// with the permissions granted to the app, and asks before it runs an app
/// whose permissions grew.
///
/// Until phase runs the allowlist proxy that reaches external hosts, an app
/// may connect over loopback only to the ports of the apps its `connect`
/// names. Each of those must be an app it depends on, and a plan whose
/// `connect` names anything else is refused. A dependency that `connect`
/// leaves out stays unreachable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Permissions {
    /// The paths the app may write besides its own state and temporary
    /// directories, which it may always write. `$STATE` stands for the
    /// app's own state directory. Any other entry is an absolute path, or a
    /// path relative to the app's checkout that stays inside it, such as
    /// `target`.
    #[serde(default)]
    pub write: BTreeSet<String>,
    /// The app ports the app may listen on.
    #[serde(default)]
    pub listen: BTreeSet<PortName>,
    /// The apps, by name, and the external hosts the app may connect to.
    /// The sandbox opens the loopback ports of these apps and of no other.
    #[serde(default)]
    pub connect: BTreeSet<String>,
    /// The names of the app's environment variables that are secrets.
    #[serde(default)]
    pub secrets: BTreeSet<String>,
}
