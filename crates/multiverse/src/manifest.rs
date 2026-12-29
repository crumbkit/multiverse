//! The manifest `mxv.toml` at a repository's root, which declares the
//! application's named ports and the processes and containers that
//! `mxv up` starts.
//!
//! The manifest is parsed strictly: a key that the schema does not declare
//! fails with [`ManifestProblem::UnknownKey`], which names its line, and
//! the key when it is a plain name. The top-level section `actions` is reserved for a later version
//! and fails with [`ManifestProblem::Reserved`]. A `[secrets.<name>]` table
//! declares a credential with the `check` command that uses it and the
//! `sign_in` command line that obtains it, or the `source` that supplies a
//! secret variable, as the `secret_source` module describes.
//!
//! Processes and containers share one set of names, and either may depend
//! on the other.
//!
//! ```toml
//! ports = ["api", "web", "dynamodb"]
//! routes = ["web"]
//! disposable = ["web/test-results/"]
//! clone_on_new = ["node_modules/"]
//!
//! [containers.dynamodb]
//! image = "amazon/dynamodb-local:2.5.4"
//! command = ["-jar", "DynamoDBLocal.jar", "-sharedDb", "-dbPath", "/data"]
//! ports = { 8000 = "dynamodb" }
//! volumes = { data = "/data" }
//!
//! [processes.api]
//! argv = ["./target/debug/api"]
//! build = ["cargo", "build", "--bin", "api"]
//! env = { RUST_LOG = "info" }
//! ports = { PORT = "api", DYNAMODB_PORT = "dynamodb" }
//! listen = "api"
//! ready = { timeout_seconds = 120 }
//! depends_on = ["dynamodb"]
//!
//! [processes.web]
//! argv = ["npm", "run", "dev"]
//! cwd = "web"
//! env = { API_URL = "http://127.0.0.1:{port.api}" }
//! ports = { PORT = "web" }
//! listen = "web"
//! depends_on = ["api"]
//!
//! [processes.worker]
//! argv = ["cargo", "run", "--bin", "worker"]
//! ready = { log = "^worker ready", timeout_seconds = 300 }
//! ```
//!
//! A process's `starmap` names the starmap file that declares the
//! variables it reads, for tools such as jumpgate that read the manifest:
//!
//! ```toml
//! [processes.cli]
//! argv = ["./target/debug/cli"]
//! cwd = "cli"
//! starmap = "cli/starmap.toml"
//! ```
//!
//! The path is relative to the top of the checkout, whatever the
//! process's `cwd`. A leading `./` and repeated or trailing `/` are
//! dropped, and an empty path, a path that starts with `/` and a path with
//! a `..` name fail with [`ManifestProblem::Invalid`]. A read against a
//! checkout, such as [`Manifest::read`], also checks that the file is a
//! regular file inside the checkout, and fails with
//! [`ManifestProblem::StarmapFile`] otherwise. The plan of `mxv up` reads
//! the file and gives the process its variables whose bind is
//! `multiverse/port` or `multiverse/url`. A process without the key names
//! none, and mxv and such tools then read `<cwd>/starmap.toml` when it
//! exists.
//!
//! A process's `build` is a command that `mxv up` and `mxv restart` run
//! before the process starts, under a place from the machine's job limiter,
//! as [`crate::Runs::build`] describes. No shell reads it. `gate = false`
//! beside it says that the build needs no place.
//!
//! `routes` names ports of `ports` that the proxy serves at the host name
//! `<port>.<workspace>.mxv.localhost`.
//!
//! An `env` value may name a host port as `{port.<name>}`, and writes a
//! literal brace as `{{` or `}}`. Any other brace fails the manifest.
//!
//! `[tasks.<name>]` tables declare the commands that `mxv run` runs, such
//! as a test suite, which `mxv up` never starts:
//!
//! ```toml
//! [tasks.test]
//! dir = "."
//! argv = ["cargo", "nextest", "run"]
//! needs = ["queues"]
//! gate = false
//! ```
//!
//! `dir` defaults to the top of the checkout, and no shell reads `argv`. A
//! task takes one place from the machine's job limiter unless `gate` is
//! `false`. `secrets` names secret variables of the task's starmap file, which
//! `starmap` names, and which `mxv run` gives it once a person approved them.
//!
//! `[service.<name>]` tables declare local AWS services, which a process
//! lists in `needs`, as [`crate::service`] describes. A process, container
//! or port may not have a name that starts with `mxv-`, which mxv keeps
//! for the apps and ports of the services' backends.
//!
//! `[workspace]` lists the origins that `mxv new --from` checks out beside
//! the repository, as the `workspace_table` module describes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use phase::AppName;
pub use phase::LogPattern;

pub use self::ignored::{IgnoredTable, ignored_tables};
pub use self::mistakes::{Mistake, MistakeKind, mistakes};
pub use self::renamed::{FormerDatabases, SharedDatabase};
pub use self::starmap_found::StarmapFound;

use crate::disposable::PathGlob;
use crate::needs::{Declared, Holder};
use crate::service::{Backend, Service};

mod check_task;
mod command;
mod container;
mod copy;
pub(crate) mod deployed;
mod env_value;
mod error;
mod held;
mod ignored;
mod joined;
mod mistakes;
mod not_parsed;
mod order;
mod other_units;
mod parse;
mod permissions;
mod process;
pub(crate) mod raw;
mod read;
mod renamed;
mod routes;
mod runnable;
mod secret_source;
mod selection;
mod services;
mod starmap_file;
mod starmap_found;
mod task_name;
mod top_level;
mod unit;
pub(crate) mod workspace_table;

use command::CommandKey;
pub use command::{BadCommand, Command};
pub use copy::ManifestCopy;
pub use env_value::EnvValue;
use error::Errors;
pub use error::{ManifestError, ManifestProblem};
pub use joined::Joined;
pub use order::UnknownUnit;
pub use other_units::OtherUnit;
pub use raw::ManifestFile;
pub(crate) use routes::{MOST_LABEL_BYTES, check_labels, host_label};
pub use secret_source::{AWS_PROFILE, AwsField, ENV, GITHUB_LOGIN, HostSource, Secret};
pub use selection::Selected;
pub(crate) use starmap_file::starmap_file_found;
pub use task_name::TaskName;
pub(crate) use top_level::{reserved_message, reserved_prefix};
pub(crate) use unit::STATE;
pub use unit::{Container, Permissions, Process, Published, Ready, ReadyCheck, Unit};
#[cfg(test)]
mod tests;

/// The name of the manifest file at a repository's root under mxv's
/// profile, [`Host::mxv`](crate::Host::mxv). Another host's file is
/// [`Host::manifest_file`](crate::Host::manifest_file).
pub const MANIFEST_FILE: &str = "mxv.toml";

/// The most bytes of a manifest that mxv reads. A larger file fails as
/// invalid.
pub const MOST_MANIFEST_BYTES: u64 = 64 * 1024;

/// The readiness timeout of a process whose `ready` table sets no
/// `timeout_seconds`.
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest readiness timeout that a manifest may set, one hour.
pub const MOST_READY_SECONDS: u64 = 3600;

/// The manifest version that this version of mxv reads. A manifest may
/// state it as `version = 1`, and a higher version fails with
/// [`ManifestProblem::Newer`].
pub const MANIFEST_VERSION: u64 = 1;

/// An application's manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    /// The named ports, in the order declared. mxv gives each workspace its
    /// own host port for each name.
    pub ports: Vec<String>,
    /// The ports, by name, that the proxy serves at a stable host name
    /// `<port>.<workspace>.mxv.localhost`. Each is one of [`Manifest::ports`]
    /// or of the ports that a manifest joins.
    pub routes: Vec<String>,
    /// The processes, by name.
    pub processes: BTreeMap<AppName, Process>,
    /// The containers, by name. No container has the name of a process.
    pub containers: BTreeMap<AppName, Container>,
    /// The globs of the repository's own disposable paths, such as
    /// `web/test-results/`, which extend the built-in [`DISPOSABLE`] set.
    /// A path that a glob matches is disposable only while git reports it
    /// as ignored.
    ///
    /// [`DISPOSABLE`]: crate::DISPOSABLE
    pub disposable: Vec<PathGlob>,
    /// The globs of the ignored directories, such as `node_modules/`, that
    /// `mxv new` clones from the repository into a new checkout, on top of
    /// the ones that the config file names.
    pub clone_on_new: Vec<PathGlob>,
    /// The local AWS services, by name, which processes list in `needs`.
    /// A workspace with several checkouts shares one set of service names,
    /// and merges equal declarations of one name.
    pub services: BTreeMap<String, Service>,
    /// The tasks that `mxv run` runs, by name. A merged manifest holds
    /// none, because [`Workspace::task_homes`] keeps each file's tasks apart.
    ///
    /// [`Workspace::task_homes`]: crate::Workspace::task_homes
    pub tasks: BTreeMap<TaskName, Task>,
    /// The credentials the workspace's work needs, by name, each with the
    /// command that proves it works and the command that signs in when it
    /// does not. `mxv preflight` runs each check.
    pub secrets: BTreeMap<String, Secret>,
    /// The `[secrets.*]` tables that name a source, by the file that
    /// declares them, as [`Manifest::needs`] holds its tables, then by name.
    pub secret_sources: BTreeMap<Holder, BTreeMap<String, HostSource>>,
    /// One sentence for each top-level table that mxv ignores although
    /// its name is close to one of mxv's own, such as `[proceses.web]`,
    /// or is phase's `[process.*]`, for each `[needs.*]` or
    /// `[provides.*]` table that [`crate::needs::parse`] refuses, and each
    /// [`Mistake`], with the file and line in front. Only the manifest that
    /// [`Workspace::manifest`] returns has the sentence of a route that no
    /// unit can serve, which has no file or line.
    ///
    /// [`Workspace::manifest`]: crate::Workspace::manifest
    pub warnings: Vec<String>,
    /// The `[needs.*]` and `[provides.*]` tables, by the file that
    /// declares them. A manifest read from one file holds them under
    /// [`Holder::Workspace`], and a workspace's merged manifest holds each
    /// checkout's under [`Holder::Checkout`] with the checkout's folder. A
    /// file that declares none adds no entry. The tables name units by
    /// their names in their own file.
    pub needs: BTreeMap<Holder, Declared>,
    /// The file that declares each process of a workspace's merged
    /// manifest, by the process's merged name: the workspace manifest, or
    /// the `mxv.toml` of the checkout in a folder. A manifest read from one
    /// file holds none.
    pub declared_by: BTreeMap<AppName, Holder>,
    /// The `[deployed.<folder>]` tables of the workspace manifest, by
    /// folder. A workspace's checkout's own file holds none, because mxv
    /// drops its tables with a warning: only the workspace manifest marks
    /// a provider as deployed.
    pub deployed: BTreeMap<String, deployed::Deployed>,
    /// The databases that the postgres services of a workspace's checkouts
    /// had before the workspace gained its second checkout or before mxv
    /// gave each checkout's postgres service its prefix. Only a merged
    /// manifest holds any.
    pub former_databases: FormerDatabases,
    /// The prefix of a checkout's own `mxv.toml` that a workspace with one
    /// checkout reads, which its mysql services' databases and its
    /// processes' MySQL accounts take, as a merged manifest's names already
    /// do; `None` for any other manifest.
    pub mysql_prefix: Option<String>,
}

/// A command that `mxv run` runs, declared under `[tasks.<name>]`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Task {
    /// The directory it runs in, relative to the checkout.
    pub dir: PathBuf,
    /// Its program and arguments, which no shell reads.
    pub argv: Command,
    /// The services whose variables it receives.
    pub needs: Vec<String>,
    /// Whether it takes a place from the machine's job limiter.
    pub gate: bool,
    /// The variables whose secrets it receives once a person approved them.
    pub secrets: Vec<String>,
    /// The starmap file that declares them, relative to the checkout, or `None`
    /// for `<dir>/starmap.toml`.
    pub starmap: Option<PathBuf>,
}

impl Manifest {
    /// Returns the process or container `name`, or `None`.
    #[must_use]
    pub fn unit(&self, name: &str) -> Option<Unit<'_>> {
        self.processes
            .get(name)
            .map(Unit::Process)
            .or_else(|| self.containers.get(name).map(Unit::Container))
    }

    /// Returns the name of the process or container that listens on or
    /// publishes the port `port`, or `None` when no unit does.
    #[must_use]
    pub fn listener_of(&self, port: &str) -> Option<String> {
        self.listeners()
            .into_iter()
            .find(|(listened, _)| listened == port)
            .map(|(_, unit)| unit)
    }

    /// Returns the extra host names of the process or container `unit`, or
    /// none when it lists none or does not exist.
    #[must_use]
    pub fn hosts_of(&self, unit: &str) -> &[String] {
        match self.unit(unit) {
            Some(Unit::Process(process)) => &process.hosts,
            Some(Unit::Container(container)) => &container.hosts,
            None => &[],
        }
    }

    /// Returns each port that a process listens on or a container
    /// publishes, with the unit's name.
    fn listeners(&self) -> Vec<(String, String)> {
        self.processes
            .iter()
            .filter_map(|(name, process)| {
                process
                    .listen
                    .as_ref()
                    .map(|port| (port.clone(), name.to_string()))
            })
            .chain(self.containers.iter().flat_map(|(name, container)| {
                container
                    .ports
                    .iter()
                    .map(|published| (published.port.clone(), name.to_string()))
            }))
            .collect()
    }

    /// Returns the backends that the manifest's services run on, in order.
    #[must_use]
    pub fn backends(&self) -> BTreeSet<Backend> {
        crate::service::backends(self.services.values())
    }

    /// Returns the ports that the workspace's port ledger holds for the
    /// manifest: its own ports, then the port of each kind of its
    /// services, which [`crate::ServiceKind::port`] names, once each.
    #[must_use]
    pub fn ledger_ports(&self) -> Vec<String> {
        self.ports
            .iter()
            .cloned()
            .chain(
                crate::service::ports(self.services.values())
                    .into_iter()
                    .map(str::to_owned),
            )
            .collect()
    }

    /// Returns the services that `process` needs, by name, in the order it
    /// lists them, leaving out a name that the manifest does not declare.
    pub fn needed<'a>(
        &'a self,
        process: &'a Process,
    ) -> impl Iterator<Item = (&'a String, &'a Service)> {
        process
            .needs
            .iter()
            .filter_map(|name| self.services.get_key_value(name))
    }
}
