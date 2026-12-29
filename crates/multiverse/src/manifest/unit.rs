//! The processes and containers that a manifest declares, with their
//! permissions and readiness checks.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use phase::{AppName, LogPattern};

use super::{Command, EnvValue, OtherUnit};
use crate::redacted::Redacted;

/// One process or container of a manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit<'a> {
    /// A process.
    Process(&'a Process),
    /// A container.
    Container(&'a Container),
}

impl<'a> Unit<'a> {
    /// Returns the processes and containers that start, and are ready,
    /// before this one.
    #[must_use]
    pub fn depends_on(self) -> &'a [AppName] {
        match self {
            Unit::Process(process) => &process.depends_on,
            Unit::Container(container) => &container.depends_on,
        }
    }

    /// Returns the readiness check, or `None`.
    #[must_use]
    pub const fn ready(self) -> Option<&'a Ready> {
        match self {
            Unit::Process(process) => process.ready.as_ref(),
            Unit::Container(container) => container.ready.as_ref(),
        }
    }
}

/// One container of a manifest, which `mxv up` runs with the docker CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Container {
    /// The image, pinned by a tag other than `latest` or by a digest.
    pub image: String,
    /// The arguments that replace the image's command, or `None` to keep
    /// it.
    pub command: Option<Vec<String>>,
    /// The variables that the container receives. Their values are
    /// [`Redacted`], so no row, log or error shows them.
    pub env: BTreeMap<String, Redacted>,
    /// The container ports that mxv publishes on the loopback address, in
    /// the order of their container port.
    pub ports: Vec<Published>,
    /// The named volumes that the container mounts: each key names a
    /// volume, which belongs to the workspace, and each value is the
    /// absolute path it mounts at inside the container.
    pub volumes: BTreeMap<String, String>,
    /// The owner that the root directory of each named volume gets, as
    /// phase's numeric `uid` or `uid:gid`, or `keep` to leave each volume
    /// as it is. `None` leaves the choice to phase, which gives the
    /// volumes to the user that the container runs as.
    pub owner: Option<String>,
    /// The check that tells `mxv up` the container is ready, or `None`
    /// when it counts as started once it has run for a short grace period.
    /// A container that publishes one port and has no `ready` table is
    /// ready when that port answers.
    pub ready: Option<Ready>,
    /// The processes and containers that start, and are ready, before this
    /// one.
    pub depends_on: Vec<AppName>,
    /// The units of other checkouts that `depends_on` names, until the
    /// workspace's merged manifest adds them to `depends_on`.
    pub other_units: Vec<OtherUnit>,
    /// The extra host names that the proxy serves as more hosts of the
    /// route whose port the container publishes.
    pub hosts: Vec<String>,
}

/// A container port that mxv publishes as a named port.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Published {
    /// The TCP port inside the container.
    pub container: u16,
    /// The port of [`Manifest::ports`] that it is published on.
    ///
    /// [`Manifest::ports`]: super::Manifest::ports
    pub port: String,
}

/// One process of a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Process {
    /// The program and its arguments, as separate values. No shell reads
    /// them.
    pub argv: Command,
    /// The directory the process starts in, relative to the repository's
    /// root. It defaults to `.`.
    pub cwd: PathBuf,
    /// The variables that the process receives on top of mxv's own
    /// environment, whose values may name host ports.
    pub env: BTreeMap<String, EnvValue>,
    /// The ports that the process receives: each key is the name of an
    /// environment variable, and each value names a port of
    /// [`Manifest::ports`].
    ///
    /// [`Manifest::ports`]: super::Manifest::ports
    pub ports: BTreeMap<String, String>,
    /// The port that the process listens on, which is one of the ports it
    /// receives, or `None`. A port has at most one listener, and `mxv up`
    /// checks that the port is free before it starts the listener.
    pub listen: Option<String>,
    /// The check that tells `mxv up` the process is ready, or `None` when
    /// the process counts as started once it has run for a short grace
    /// period. A listener without a `ready` table is ready when its listen
    /// port accepts a connection.
    pub ready: Option<Ready>,
    /// The processes that start, and are ready, before this one.
    pub depends_on: Vec<AppName>,
    /// The units of other checkouts that `depends_on` names, until the
    /// workspace's merged manifest adds them to `depends_on`.
    pub other_units: Vec<OtherUnit>,
    /// Whether the process runs to completion: it is ready when it exits
    /// with status 0.
    pub oneshot: bool,
    /// What the process may do under phase's sandbox, or `None` when it
    /// runs unsandboxed. An empty [`Permissions`] runs it sandboxed with no
    /// grants beyond phase's own.
    pub permissions: Option<Permissions>,
    /// The services that the process uses, by name. The process starts
    /// after their backends are ready and their resources exist, and
    /// receives their variables.
    pub needs: Vec<String>,
    /// The command that builds the process, which `mxv up` and `mxv
    /// restart` run before they start it, or `None` when it has no build
    /// step. It is not part of phase's plan, so a change to it alone does
    /// not restart a running process.
    pub build: Option<Command>,
    /// Whether the build waits for a place from the machine's job limiter,
    /// which is `true` unless the manifest says otherwise. It is `true` for a
    /// process without a build.
    pub gate: bool,
    /// The extra host names that the proxy serves as more hosts of the
    /// route whose port the process listens on.
    pub hosts: Vec<String>,
    /// The starmap file that declares the variables the process reads, or
    /// `None` when the process names none, and tools such as jumpgate then
    /// read `<cwd>/starmap.toml`. Its path is relative to the top of the
    /// checkout, whatever the process's `cwd`, and holds no `..`. A merged
    /// manifest holds it as an absolute path below the directory that its
    /// file's paths are relative to. mxv checks that the file exists, and
    /// the plan of `mxv up` reads its provided variables.
    pub starmap: Option<PathBuf>,
}

/// What a sandboxed process may do beyond what phase's sandbox always
/// allows, which is to read its checkout and the system's directories and
/// to write its own state and temporary directories.
///
/// phase's first-stage sandbox lets a process connect over loopback only to
/// the ports of the units that `connect` names. `connect` must name only
/// units of `depends_on`, and the manifest fails otherwise. A unit of
/// `depends_on` that `connect` leaves out is unreachable. A sandboxed process
/// cannot reach any external host until phase runs its allowlist proxy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Permissions {
    /// The paths that the process may write: `$STATE`, the process's own
    /// state directory, or a path relative to the checkout without `..`,
    /// such as `target`. A merged manifest holds each relative path as an
    /// absolute path below the directory that its file's paths are
    /// relative to.
    pub write: BTreeSet<String>,
    /// The ports of [`Manifest::ports`] that the process may listen on.
    /// Each is its `listen` port or a port it receives, and a process with
    /// a `listen` port must name it.
    ///
    /// [`Manifest::ports`]: super::Manifest::ports
    pub listen: BTreeSet<String>,
    /// The processes and containers that the process may connect to, each
    /// one a unit that it depends on.
    pub connect: BTreeSet<AppName>,
}

/// The write path of a process's [`Permissions`] that names the process's
/// own state directory.
pub(crate) const STATE: &str = "$STATE";

/// A readiness check, which must pass within the timeout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ready {
    /// What `mxv up` waits for.
    pub check: ReadyCheck,
    /// How long `mxv up` waits.
    pub timeout: Duration,
}

/// What a readiness check waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadyCheck {
    /// A TCP connection to the named port of [`Manifest::ports`] on the
    /// loopback address succeeds.
    ///
    /// [`Manifest::ports`]: super::Manifest::ports
    Port(String),
    /// The process writes a log line that matches the pattern, after
    /// `mxv up` started it. A process that listens on no port, such as a
    /// worker that reads a queue, uses it.
    Log(LogPattern),
}
