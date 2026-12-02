//! The plan that phase runs a workspace's app from, built from the
//! workspace's manifest, its record's stable id and its ports in the port
//! ledger, and the environment source that gives each process its values.
//!
//! A unit is one entry of the manifest's `[processes.*]` or
//! `[containers.*]` tables, and that is the word mxv shows its users.
//! Each unit is one phase app, named after the unit, and each app has one
//! phase process, named [`MAIN`]. A unit's `depends_on` becomes its app's
//! `depends`. phase names a container app's compose project
//! `phase-<hash>-<unit>`, where `<hash>` is 16 hex digits of a hash of the
//! workspace's stable id, and its container `phase-<hash>-<unit>.main`.
//!
//! phase starts a host process with only `PATH` and `HOME` of the caller's
//! environment, so the plan declares by name every other variable that a
//! process receives, and [`ManifestEnvironment`] resolves each name. A host
//! process receives its manifest `env`, its port variables, the provided
//! variables of its starmap file, which the `provided` module resolves, and
//! the variables of [`PASSED_THROUGH`] that the caller's environment holds.
//! The plan also names the secret and generated variables of its starmap
//! file, which the `secrets` module reads, and gives them no value: `up`
//! reads their values before phase starts the process, and the source that
//! adds them hands them to phase. A container receives only its manifest
//! `env`. The plan declares every
//! variable of [`PASSED_THROUGH`] for each host process, and marks each one
//! that the manifest does not set as optional, so phase starts the process
//! without the ones that the caller's environment lacks. The plan, and its
//! digest, are therefore the same whichever shell runs `mxv up`.
//!
//! A manifest with services adds a container app for each backend, named
//! and published as [`crate::service::Backend::app`], and the host oneshot
//! `mxv-provision`, which depends on the backends. A process that needs a
//! service depends on the service's backend and on `mxv-provision`, and
//! receives the service's variables. No variable of the caller's
//! environment whose name starts with `AWS_` is in [`PASSED_THROUGH`], so
//! such a process receives only the AWS variables that mxv sets.
//!
//! [`build_with_task`] adds one more host app, [`TASK_APP`], which only
//! `mxv run` asks for, so the plan of `mxv up` never holds a task.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::num::NonZeroU16;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use hmac::{Hmac, KeyInit as _, Mac as _};
use phase::{
    AppName, AppPlan, AppliedEnvironment, EnvironmentError, EnvironmentSource, ImageReference,
    Plan, PortName, Probe, ProbeCheck, ProcessName, ProcessPlan, RunnerKind, Source, VolumeName,
    WorkspaceId,
};
use sha2::Sha256;

use crate::manifest::{Container, Manifest, Process, ReadyCheck, Unit};
use crate::name::WorkspaceName;
use crate::needs::{self, CheckFailures};
use crate::record::Workspace;
use crate::redacted::Redacted;
use crate::runs::ProcessNote;
use crate::service::Service;

mod native;
pub(crate) mod provided;
pub(crate) mod secrets;
mod services;
#[cfg(test)]
mod tests;
mod urls;

pub(crate) use native::Native;
pub(crate) use services::{BACKEND_READY_TIMEOUT, PROVISION_TIMEOUT};
use services::{service_apps, service_connects, service_depends, service_inputs};
pub(crate) use urls::ProxyUrls;

/// The name of the one process of each unit's app.
pub const MAIN: &str = "main";

/// The name of the app that holds a task while `mxv run` runs it. It starts
/// with [`crate::service::RESERVED_PREFIX`], so no unit of a manifest can
/// have it.
pub(crate) const TASK_APP: &str = "mxv-task";

/// The prefix of the variable that gives a task the host port of one of the
/// workspace's named ports.
const PORT_VARIABLE_PREFIX: &str = "MXV_PORT_";

/// The variables of the caller's environment that a host process receives
/// when the caller's environment holds them, on top of `PATH` and `HOME`,
/// which phase passes itself. They cover the locale, the terminal, the
/// user, the temporary and XDG directories, and the tool managers that
/// `cargo run`, `pnpm run dev` and `sh -c` rely on. The locale variables
/// are `LANG`, `LANGUAGE` and the standard `LC_` categories; another
/// variable whose name starts with `LC_`, such as `LC_TERMINAL`, does not
/// pass, because the plan names each variable. Credentials, such as cloud
/// keys and tokens, and build overrides, such as `RUSTFLAGS` or
/// `CARGO_TARGET_DIR`, do not pass.
pub const PASSED_THROUGH: &[&str] = &[
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_ADDRESS",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NAME",
    "LC_NUMERIC",
    "LC_PAPER",
    "LC_TELEPHONE",
    "LC_TIME",
    "TZ",
    "TERM",
    "COLORTERM",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "NVM_DIR",
    "PNPM_HOME",
    "COREPACK_HOME",
    "NPM_CONFIG_PREFIX",
    "NODE_EXTRA_CA_CERTS",
    "NODE_USE_SYSTEM_CA",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "MISE_DATA_DIR",
    "MISE_CONFIG_DIR",
    "MISE_CACHE_DIR",
    "SSH_AUTH_SOCK",
    "RUST_LOG",
    "RUST_BACKTRACE",
];

/// The variables that phase gives every host process from the caller's
/// environment itself. A manifest may not set them.
pub const PHASE_SETS: &[&str] = &["PATH", "HOME"];

/// Reports whether `name` is a variable that chooses the docker program,
/// its configuration or its daemon, which phase's `docker exec` receives.
fn chooses_docker(name: &str) -> bool {
    name.starts_with("DOCKER_")
}

/// Reports whether a host process receives the caller's variable `name`.
fn passes(name: &str) -> bool {
    PASSED_THROUGH.contains(&name)
}

/// The environment that mxv's `main` read, which phase's keepers and the
/// processes they start receive part of: `PATH` and `HOME`, and the
/// variables of [`PASSED_THROUGH`]. It also keeps the variables whose names
/// start with `DOCKER_`, which only phase's `docker exec` receives, and
/// `OP_ACCOUNT`, `OP_SERVICE_ACCOUNT_TOKEN` and the `OP_SESSION_`
/// variables, which only decide whether `up` reads 1Password through
/// starmap's agent, and which no process receives. A variable whose name
/// or value is not UTF-8 is left out.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CallerEnvironment {
    /// The variables, by name.
    vars: BTreeMap<String, Redacted>,
}

impl std::fmt::Debug for CallerEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CallerEnvironment")
            .field("names", &self.vars.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl CallerEnvironment {
    /// Returns the environment of `vars`, such as `std::env::vars_os()`,
    /// keeping only the variables that phase or a host process receives.
    pub fn from_vars(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        let vars = vars
            .into_iter()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .filter(|(name, _)| {
                passes(name)
                    || chooses_docker(name)
                    || secrets::reads_one_password(name)
                    || PHASE_SETS.contains(&name.as_str())
            })
            .map(|(name, value)| (name, Redacted::new(value)))
            .collect();
        Self { vars }
    }

    /// Returns the directories of the caller's `PATH`, in order.
    #[must_use]
    pub fn path_dirs(&self) -> Vec<PathBuf> {
        self.vars
            .get("PATH")
            .map(|path| std::env::split_paths(path.reveal()).collect())
            .unwrap_or_default()
    }

    /// Returns `PATH` and `HOME`, for phase's inherited variables.
    pub(crate) fn inherited(&self) -> BTreeMap<String, String> {
        PHASE_SETS
            .iter()
            .filter_map(|name| {
                self.vars
                    .get(*name)
                    .map(|value| ((*name).to_owned(), value.reveal().to_owned()))
            })
            .collect()
    }

    /// Returns `PATH`, `HOME` and the variables whose names start with
    /// `DOCKER_`, as the only environment of phase's `docker exec`.
    pub(crate) fn docker_environment(&self) -> BTreeMap<String, String> {
        self.vars
            .iter()
            .filter(|(name, _)| chooses_docker(name) || PHASE_SETS.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), value.reveal().to_owned()))
            .collect()
    }

    /// Returns the variables that tell `op` and starmap's agent which
    /// 1Password account to use or that `op` need not prompt, by name.
    pub(crate) fn one_password(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars
            .iter()
            .filter(|(name, _)| secrets::reads_one_password(name))
            .map(|(name, value)| (name.as_str(), value.reveal()))
    }

    /// Returns the variables that a host process receives, by name.
    pub(crate) fn passed(&self) -> impl Iterator<Item = (&String, &Redacted)> {
        self.vars.iter().filter(|(name, _)| passes(name))
    }
}

/// A manifest that phase cannot run, though it parses: what is wrong, in a
/// sentence that names the unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unrunnable {
    /// What kind of problem it is.
    pub kind: UnrunnableKind,
    /// The process or container, or `None` when the problem is the whole
    /// plan's.
    pub unit: Option<String>,
    /// What is wrong.
    pub message: String,
}

/// A provided variable's bind: the variable, the unit it names and the
/// port it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvidedBind {
    /// The variable.
    pub variable: String,
    /// The unit that the bind names.
    pub app: String,
    /// The port that the bind names.
    pub port: String,
}

/// A bind of a provided variable that names no port of the workspace: the
/// process that reads it, the variable, what the bind names, and what is
/// wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedBind {
    /// The process whose starmap file holds the variable.
    pub unit: String,
    /// The variable.
    pub variable: String,
    /// What the bind names: a unit and its port, a need, a deployed
    /// provider, or nothing that mxv could read.
    pub target: BindTarget,
    /// What is wrong, in a clause.
    pub reason: String,
    /// The sentence that names the starmap file, the process, the
    /// variable, the unit and port or the need, and what is wrong.
    pub message: String,
}

/// What a refused bind names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BindTarget {
    /// A unit, by `process` or `app`, and its port.
    Unit {
        /// The unit as `process` or `app` gives it, or empty when the bind
        /// gives neither.
        app: String,
        /// The port that the bind names, or `listen` when it names none.
        port: String,
        /// The checkout folder that the bind names as
        /// `<checkout>/<unit>`, or `None` when it names a unit by its bare
        /// name.
        checkout: Option<String>,
    },
    /// A need, by `need`.
    Need(Box<NeedTarget>),
    /// A provider that a `[deployed.<folder>]` table of the workspace
    /// manifest gives, whose URL starmap refused for a reason of its own.
    Deployed {
        /// The folder of the deployed table.
        folder: String,
    },
    /// Nothing that mxv could read, because starmap refused the bind
    /// before mxv read what it names.
    Unread,
}

/// The need that a refused bind names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedTarget {
    /// The need's name.
    pub name: String,
    /// The manifest file that declares the needs of the process, which
    /// should hold the need.
    pub file: PathBuf,
    /// The need's repository when the workspace has no checkout of it, or
    /// `None` otherwise.
    pub missing_repo: Option<MissingRepo>,
    /// The folder of the `[deployed.<folder>]` table that gives the
    /// need's provider, or `None` when no deployed table gives it.
    pub deployed: Option<String>,
}

/// The repository of a need that the workspace has no checkout of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingRepo {
    /// The origin of the repository as mxv's output names it, such as
    /// `github.com/acme/dispatcher`, with any password of its URL left
    /// out. It is text because a parsed origin keeps the password.
    pub origin: String,
    /// Whether mxv left out of `origin` a password that the need's URL
    /// carries, so the person's git credential helper must supply it.
    pub credential_removed: bool,
}

/// The binds that a check refused, at least one, in the order of their
/// process and then their variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedBinds {
    /// The first bind.
    first: RefusedBind,
    /// The binds after the first.
    rest: Vec<RefusedBind>,
}

impl RefusedBinds {
    /// Returns the binds of `binds`, sorted by process and then variable,
    /// or `None` when `binds` is empty.
    pub(crate) fn sorted(mut binds: Vec<RefusedBind>) -> Option<Self> {
        binds.sort_by(|left, right| {
            (&left.unit, &left.variable).cmp(&(&right.unit, &right.variable))
        });
        binds.dedup();
        let mut binds = binds.into_iter();
        let first = binds.next()?;
        Some(Self {
            first,
            rest: binds.collect(),
        })
    }

    /// Returns the first bind.
    #[must_use]
    pub fn first(&self) -> &RefusedBind {
        &self.first
    }

    /// Returns every bind, the first one first.
    pub fn iter(&self) -> impl Iterator<Item = &RefusedBind> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// Returns how many binds there are, at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        1 + self.rest.len()
    }

    /// Reports whether there are no binds, which is never so.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }
}

/// The kind of problem that stops phase from running a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnrunnableKind {
    /// The plan breaks one of phase's rules, such as a process that sets
    /// `PATH`.
    Plan,
    /// A variable of a process's starmap file whose bind is
    /// `multiverse/port` or `multiverse/url` names a unit or a port that
    /// the workspace's manifest does not have, names a unit that listens on
    /// no port, or has a qualifier that the bind does not take. The
    /// failure lists every such bind of every host process that the check
    /// read, each optional one included, but leaves out an optional bind
    /// that names a checkout the workspace does not have, which the plan
    /// leaves unset.
    ProvidedUnknown(Box<RefusedBinds>),
    /// A required variable of a process's starmap file whose bind is
    /// `multiverse/port` or `multiverse/url` names a unit and port of the
    /// workspace's manifest that the workspace holds no host port for yet,
    /// such as before its first `mxv up`.
    ProvidedUnassigned(Box<ProvidedBind>),
    /// A process's starmap file does not parse as a starmap file, cannot
    /// be read, or is a default `<cwd>/starmap.toml` that is a symbolic
    /// link, is not a regular file or reaches outside its checkout.
    StarmapInvalid {
        /// The file, by its path relative to the checkout of its process,
        /// or `None` when it lies outside that checkout. A consumer prints
        /// it only when [`crate::quoted_path`] quotes it.
        file: Option<PathBuf>,
    },
    /// The dependency plan of the start fails one or more of the checks of
    /// [`crate::needs::check`], such as a manifest `env` value for a
    /// variable that the unit's starmap file declares a secret. The failure
    /// lists each check, unit and variable, and quotes no value.
    Check(Box<CheckFailures>),
    /// A server that a native service runs is missing from the PATH that
    /// host processes receive, or older than the oldest version mxv drives.
    HostBinary {
        /// Why: `mxv::service::binary_missing` or `binary_too_old`.
        code: crate::host_binary::BinaryRefusalCode,
        /// The program, such as `postgres` or `initdb`.
        program: &'static str,
    },
    /// The workspace's PostgreSQL cluster was made by another major version
    /// than the `postgres` on PATH, which cannot open it.
    ClusterVersion,
}

/// The plan of a workspace's app and the values of each app's variables.
pub(crate) struct Built {
    /// The plan.
    pub(crate) plan: Plan,
    /// The values that each app's process receives.
    pub(crate) environment: ManifestEnvironment,
    /// What the plan found about each unit, by unit name, such as the
    /// provided variables it left unset.
    pub(crate) notes: BTreeMap<String, Vec<ProcessNote>>,
    /// The dependency plan of the units, which passed every check of
    /// [`crate::needs::check`], boxed so that the plan stays small.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the checks read the plan while it is built, and only the tests read it afterwards"
        )
    )]
    pub(crate) needs: Box<needs::Plan>,
}

/// What [`build`] builds the plan from.
pub(crate) struct Inputs<'a> {
    /// The manifest.
    pub(crate) manifest: &'a Manifest,
    /// The workspace's name.
    pub(crate) workspace: &'a WorkspaceName,
    /// The workspace's stable id.
    pub(crate) id: &'a WorkspaceId,
    /// The checkout that holds the manifest, an absolute path. A process
    /// whose `cwd` is relative runs from it.
    pub(crate) checkout: &'a Path,
    /// The directories that a process whose `cwd` is absolute may run in,
    /// which [`roots`] lists for a workspace: a merged manifest gives each
    /// process the absolute directory of its checkout or of the workspace.
    /// Such a process's source is the root that holds its `cwd`, and its
    /// `cwd` becomes the rest of the path.
    pub(crate) roots: Vec<PathBuf>,
    /// The workspace's own directory, which holds its checkouts, its
    /// manifest and its `AGENTS.md`, with the host's manifest file name,
    /// or `None` when the plan is built without a workspace on disk.
    pub(crate) workspace_dir: Option<(&'a Path, &'a str)>,
    /// The workspace's host ports, by port name.
    pub(crate) ports: &'a BTreeMap<String, u16>,
    /// How long a process gets after its stop signal.
    pub(crate) grace: Duration,
    /// The caller's environment.
    pub(crate) caller: &'a CallerEnvironment,
    /// The command that starts mxv's own apps, such as the mxv program and
    /// `phase`, or `None` when it is unknown. `mxv-provision` adds
    /// `provision` and the resources as one JSON argument, and
    /// `mxv-services` adds `services` and its listeners. A manifest with
    /// services cannot run without it.
    pub(crate) own_command: Option<Vec<String>>,
    /// The names that the proxy serves for the workspace's routes, which
    /// give each host process and task its URL variables.
    pub(crate) urls: ProxyUrls,
    /// Whether the plan reads each host process's starmap file and gives
    /// the process its provided variables. The check of one manifest file,
    /// which knows neither the checkout's directory nor the other
    /// checkouts' units, reads none.
    pub(crate) read_starmaps: bool,
    /// Each checkout of the workspace with the bare mirror that its clone
    /// borrows from, which a bind that names a need matches against the
    /// need's repository. It is empty when the plan is built without a
    /// workspace record.
    pub(crate) origins: Vec<CheckoutOrigin>,
    /// The host's servers that the native services run and the workspace's
    /// service data.
    pub(crate) native: Native,
}

/// A checkout of a workspace as a plan sees it: its folder and the key of
/// the bare mirror of its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckoutOrigin {
    /// The checkout's folder in the workspace.
    pub(crate) folder: String,
    /// The mirror that the clone borrows from.
    pub(crate) mirror: CheckoutMirror,
}

/// The mirror of a checkout, as a need's repository is matched against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CheckoutMirror {
    /// The checkout is a worktree with no mirror, which only an old
    /// workspace holds.
    Worktree,
    /// The clone borrows from the mirror whose path below the mirror
    /// directory is this key, such as `github.com/acme/app.git`.
    Key(PathBuf),
    /// The clone borrows from a mirror outside the mirror directory, or
    /// the plan does not know the mirror directory, so its key is not
    /// known.
    Elsewhere,
}

/// Returns each checkout of `workspace` with the key of its mirror below
/// `mirrors`, the mirror directory, from the workspace's record.
pub(crate) fn origins(workspace: &Workspace, mirrors: Option<&Path>) -> Vec<CheckoutOrigin> {
    workspace
        .checkouts
        .iter()
        .map(|checkout| CheckoutOrigin {
            folder: checkout.path.file_name().map_or_else(
                || checkout.name.clone(),
                |folder| folder.to_string_lossy().into_owned(),
            ),
            mirror: match checkout.mirror() {
                None => CheckoutMirror::Worktree,
                Some(mirror) => mirrors
                    .and_then(|mirrors| mirror.strip_prefix(mirrors).ok())
                    .map_or(CheckoutMirror::Elsewhere, |key| {
                        CheckoutMirror::Key(key.to_path_buf())
                    }),
            },
        })
        .collect()
}

/// Returns the command that a manifest's check builds its plan with, which
/// stands in for the mxv program that `up` names.
pub(crate) fn checking_own_command() -> Vec<String> {
    vec!["/mxv".to_owned(), "phase".to_owned()]
}

/// Returns the directories that a process of `workspace`'s merged manifest
/// may run in: each checkout's directory, then the workspace's own, so the
/// checkout that holds a process's directory is found before the
/// workspace that holds every checkout.
pub(crate) fn roots(workspace: &Workspace) -> Vec<PathBuf> {
    workspace
        .checkouts
        .iter()
        .map(|checkout| checkout.path.clone())
        .chain(std::iter::once(workspace.path.clone()))
        .collect()
}

/// Returns the source directory of `process`, named `name`, and the
/// directory it runs in relative to that source, or `None` when it runs at
/// the source's top.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the process's `cwd` is absolute and lies in
/// none of `inputs.roots`.
pub(crate) fn placed(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<(PathBuf, Option<PathBuf>), Unrunnable> {
    let relative =
        |cwd: &Path| (cwd != Path::new(".") && cwd != Path::new("")).then(|| cwd.to_path_buf());
    if !process.cwd.is_absolute() {
        return Ok((inputs.checkout.to_path_buf(), relative(&process.cwd)));
    }
    // `api/../web` in the workspace manifest runs in the checkout `web`, so
    // the path is resolved before its root is chosen.
    let cwd = lexical(&process.cwd);
    inputs
        .roots
        .iter()
        .find_map(|root| {
            cwd.strip_prefix(lexical(root))
                .ok()
                .map(|rest| (root.clone(), relative(rest)))
        })
        .ok_or_else(|| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the process `{name}` runs in {}, which is in none of the workspace's checkouts",
                process.cwd.display()
            ),
        })
}

/// Returns `path` with each `.` dropped and each `..` removing the name
/// before it, without reading the file system. A `..` at the root stays at
/// the root.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                resolved.push(other)
            }
        }
    }
    resolved
}

/// Returns the plan of every process and container of `inputs.manifest`,
/// and the values of their variables.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a unit's name is not an app name, an image
/// is not one that phase pins, or the apps break one of phase's plan
/// rules.
pub(crate) fn build(inputs: &Inputs<'_>) -> Result<Built, Unrunnable> {
    assemble(inputs, None)
}

/// What [`build_with_task`] adds to a plan.
pub(crate) struct TaskEntry<'a> {
    /// The directory that the task's source is, an absolute path.
    pub(crate) root: &'a Path,
    /// The directory it runs in, relative to `root`.
    pub(crate) dir: &'a Path,
    /// Its program and arguments.
    pub(crate) argv: Vec<String>,
    /// The services whose variables it receives, by name.
    pub(crate) services: Vec<(&'a String, &'a Service)>,
    /// The ports of its own checkout whose names differ in the merged
    /// manifest: each name in the checkout's file, with its merged name.
    pub(crate) own_ports: &'a BTreeMap<String, String>,
}

/// The plan that [`build_with_task`] returns, and the task's place in it.
pub(crate) struct BuiltTask {
    /// The plan and the values of its variables.
    pub(crate) built: Built,
    /// The app that holds the task.
    pub(crate) app: AppName,
    /// The process that runs the task.
    pub(crate) process: ProcessName,
}

/// Returns the plan that [`build`] returns, with the app [`TASK_APP`] added
/// for `task`.
///
/// # Errors
///
/// Returns the errors of [`build`].
pub(crate) fn build_with_task(
    inputs: &Inputs<'_>,
    task: &TaskEntry<'_>,
) -> Result<BuiltTask, Unrunnable> {
    let app = app_name(TASK_APP)?;
    let process = main_process()?;
    let entry = task_app(inputs, task, app.clone(), process.clone());
    Ok(BuiltTask {
        built: assemble(inputs, Some(entry))?,
        app,
        process,
    })
}

/// Returns the name of the variable that gives a task the host port of the
/// port `port`: `web-ui` is `MXV_PORT_WEB_UI`. The ports `a-b` and `a_b`
/// share one variable, and the later name wins.
fn port_variable(port: &str) -> String {
    format!("{PORT_VARIABLE_PREFIX}{}", port_suffix(port))
}

/// Returns the part of a port's variable that follows the prefix:
/// `web-ui` is `WEB_UI`. `MXV_HOST_` and `MXV_URL_` spell a route's name
/// the same way.
fn port_suffix(port: &str) -> String {
    port.chars()
        .map(|character| match character {
            '-' => '_',
            other => other.to_ascii_uppercase(),
        })
        .collect()
}

/// Returns the app of `task` and the values of its variables: those that
/// pass through from the caller, one for each of the workspace's ports,
/// and those of its services. The app declares no permissions, so it has no
/// sandbox.
///
/// A port's variable is named after its name in the merged manifest. In a
/// workspace with several checkouts that name holds the checkout's prefix,
/// so each of the task's own ports also gets a variable named after its
/// name in the checkout's file. A task's script therefore keeps working when
/// the workspace gains a checkout. The task's own ports are written last, so
/// one wins a clash with another port's variable.
fn task_app(
    inputs: &Inputs<'_>,
    task: &TaskEntry<'_>,
    app: AppName,
    process: ProcessName,
) -> (AppPlan, Vec<(String, Redacted)>) {
    let mut vars: BTreeMap<String, Redacted> = inputs
        .caller
        .passed()
        .map(|(variable, value)| (variable.clone(), value.clone()))
        .collect();
    let mut set = BTreeSet::new();
    for (variable, value) in inputs.urls.shared() {
        vars.insert(variable.clone(), Redacted::new(value));
        set.insert(variable);
    }
    for (port, number) in inputs.ports {
        let variable = port_variable(port);
        vars.insert(variable.clone(), Redacted::new(number.to_string()));
        set.insert(variable);
    }
    for (own, merged) in task.own_ports {
        if let Some(number) = inputs.ports.get(merged) {
            let variable = port_variable(own);
            vars.insert(variable.clone(), Redacted::new(number.to_string()));
            set.insert(variable);
        }
    }
    if !task.services.is_empty() {
        let login = crate::service::Login::of(
            crate::service::native::postgres::TASK_ROLE,
            inputs.native.secret.as_ref(),
        );
        for (variable, value) in crate::service::variables(
            task.services.iter().copied(),
            &inputs.manifest.services,
            inputs.ports,
            &login,
        ) {
            vars.insert(variable.clone(), Redacted::new(value));
            set.insert(variable);
        }
    }
    let mut plan = AppPlan::new(
        app,
        RunnerKind::Host,
        Source::checkout(task.root.to_path_buf(), None),
    );
    let mut main = ProcessPlan::new(process, task.argv.clone());
    main.cwd =
        (task.dir != Path::new(".") && task.dir != Path::new("")).then(|| task.dir.to_path_buf());
    main.optional_env = PASSED_THROUGH
        .iter()
        .filter(|name| !set.contains(**name))
        .map(|name| (*name).to_owned())
        .collect();
    main.env = vars
        .keys()
        .cloned()
        .chain(main.optional_env.iter().cloned())
        .collect();
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    (plan, vars.into_iter().collect())
}

/// Returns the plan of the units of `inputs.manifest` and `extra`, and the
/// values of their variables.
fn assemble(
    inputs: &Inputs<'_>,
    extra: Option<(AppPlan, Vec<(String, Redacted)>)>,
) -> Result<Built, Unrunnable> {
    let mut apps = Vec::new();
    let mut values = BTreeMap::new();
    let mut notes: BTreeMap<String, Vec<ProcessNote>> = BTreeMap::new();
    let mut dependencies = needs::Plan {
        known: provided::known(inputs),
        ..needs::Plan::default()
    };
    for (plan, vars) in service_apps(inputs)? {
        values.insert(plan.name.clone(), vars);
        apps.push(plan);
    }
    for name in inputs.manifest.start_order(&[]).unwrap_or_default() {
        let app = app_name(&name)?;
        let (plan, vars) = match inputs.manifest.unit(&name) {
            Some(Unit::Process(process)) => {
                let host = host_app(inputs, &name, &app, process)?;
                if !host.notes.is_empty() {
                    notes.insert(name.clone(), host.notes);
                }
                dependencies.units.insert(name.clone(), host.needs);
                (host.plan, host.vars)
            }
            Some(Unit::Container(container)) => {
                dependencies.units.insert(
                    name.clone(),
                    needs::UnitPlan {
                        after: container.depends_on.clone(),
                        ..needs::UnitPlan::default()
                    },
                );
                container_app(inputs, &name, &app, container)?
            }
            None => continue,
        };
        apps.push(plan);
        values.insert(app, vars);
    }
    // The checks run before phase or any build sees the plan, so a plan
    // that fails one builds and starts nothing.
    needs::check(&dependencies).map_err(|failures| Unrunnable {
        unit: Some(failures.first().unit.clone()),
        message: failures.to_string(),
        kind: UnrunnableKind::Check(Box::new(failures)),
    })?;
    if let Some((plan, vars)) = extra {
        values.insert(plan.name.clone(), vars);
        apps.push(plan);
    }
    let mut plan =
        Plan::new(inputs.workspace.clone(), inputs.id.clone(), apps).map_err(|error| {
            Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: None,
                message: format!("phase cannot run the manifest: {error}"),
            }
        })?;
    // A sandboxed app may use only its own checkout of the workspace, and
    // never the workspace manifest or `AGENTS.md`, which lie in the
    // workspace's own directory.
    if let Some((dir, manifest_file)) = inputs.workspace_dir {
        plan = plan.with_workspace_dir(
            dir.to_path_buf(),
            vec![
                dir.join(manifest_file),
                dir.join(crate::record::AGENTS_FILE),
            ],
        );
    }
    Ok(Built {
        plan,
        environment: ManifestEnvironment { values },
        notes,
        needs: Box::new(dependencies),
    })
}

/// Returns what each host process of `units`, unit names of
/// `inputs.manifest`, asks the sandbox for: its permissions as [`build`]
/// puts them in the plan, or that it runs outside the sandbox when it
/// declares none. It needs no ports, so it runs before `up` gives the
/// workspace any. Containers are left out, because the permissions table
/// applies to host processes alone, and so are mxv's own apps, such as
/// `mxv-provision`, which mxv writes itself.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] for the
/// first starmap file that cannot be read or does not parse, alone. Once
/// every unit's file is read, it returns one
/// [`UnrunnableKind::ProvidedUnknown`] that lists the wrong binds of every
/// unit. Only when no bind is wrong does it return [`Unrunnable`] as
/// [`build`] does for the first unit whose name, `cwd` or permissions
/// phase cannot run, so a wrong bind is reported first, as it was when the
/// check stopped at the first unit with one.
pub(crate) fn permissions(
    inputs: &Inputs<'_>,
    units: &[String],
) -> Result<BTreeMap<AppName, phase::Grant>, Unrunnable> {
    let mut requested = BTreeMap::new();
    let mut refused = Vec::new();
    let mut unrunnable = None;
    for name in units {
        let Some(process) = inputs.manifest.processes.get(name) else {
            continue;
        };
        // A wrong bind in the process's starmap file fails after the
        // loop, before any build runs or any port is given, together with
        // the wrong binds of every other process.
        match permission(inputs, name, process, &mut refused) {
            Ok((app, grant)) => {
                requested.insert(app, grant);
            }
            Err(Held::Invalid(failure)) => return Err(failure),
            Err(Held::Unrunnable(failure)) => {
                unrunnable.get_or_insert(failure);
            }
        }
    }
    if let Some(failure) = provided::refusal(refused).or(unrunnable) {
        return Err(failure);
    }
    Ok(requested)
}

/// A failure of one unit in [`permissions`]: a starmap file that cannot be
/// read or does not parse, which the check returns at once, or another
/// problem, which waits until the check has read every unit's binds.
enum Held {
    /// A starmap file that cannot be read or does not parse.
    Invalid(Unrunnable),
    /// A unit whose name, `cwd` or permissions phase cannot run.
    Unrunnable(Unrunnable),
}

/// Returns the app name and grant of the process `name`, after adding the
/// wrong binds of its starmap file to `refused`.
///
/// # Errors
///
/// Returns [`Held::Invalid`] for a starmap file that cannot be read or
/// does not parse, and [`Held::Unrunnable`] for a name, `cwd` or
/// permissions that phase cannot run.
fn permission(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    refused: &mut Vec<RefusedBind>,
) -> Result<(AppName, phase::Grant), Held> {
    let (source, _) = placed(inputs, name, process).map_err(Held::Unrunnable)?;
    refused.extend(provided::check(inputs, name, process).map_err(|failure| {
        if matches!(failure.kind, UnrunnableKind::StarmapInvalid { .. }) {
            Held::Invalid(failure)
        } else {
            Held::Unrunnable(failure)
        }
    })?);
    let secret_names = secrets::names(inputs, name, process).map_err(|failure| {
        if matches!(failure.kind, UnrunnableKind::StarmapInvalid { .. }) {
            Held::Invalid(failure)
        } else {
            Held::Unrunnable(failure)
        }
    })?;
    let permissions = process
        .permissions
        .as_ref()
        .map(|permissions| {
            let mut granted = app_permissions(name, permissions, &source)?;
            granted
                .connect
                .extend(service_connects(inputs.manifest, process));
            granted.secrets.extend(secret_names);
            Ok(granted)
        })
        .transpose()
        .map_err(Held::Unrunnable)?;
    Ok((
        app_name(name).map_err(Held::Unrunnable)?,
        phase::Grant::of(permissions.as_ref()),
    ))
}

/// Returns the app name of the unit `name`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when `name` is not an app name, such as one with
/// an uppercase letter.
pub(crate) fn app_name(name: &str) -> Result<AppName, Unrunnable> {
    AppName::try_from(name.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "`{name}` is not a name phase can run, which holds 1 to 64 lowercase letters, digits, '-' and '_' and starts with a letter or a digit: {error}"
        ),
    })
}

/// Returns the process name [`MAIN`].
fn main_process() -> Result<ProcessName, Unrunnable> {
    ProcessName::try_from(MAIN.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: None,
        message: format!("{MAIN}: {error}"),
    })
}

/// Returns the phase port name of the port `port` of `unit`.
fn port_name(unit: &str, port: &str) -> Result<PortName, Unrunnable> {
    PortName::try_from(port.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(unit.to_owned()),
        message: format!("the port `{port}` of `{unit}` is not a port name phase accepts: {error}"),
    })
}

/// Returns the app ports of `unit`: each of `names` with the host port
/// that the workspace holds for it.
fn app_ports<'n>(
    inputs: &Inputs<'_>,
    unit: &str,
    names: impl IntoIterator<Item = &'n str>,
) -> Result<BTreeMap<PortName, NonZeroU16>, Unrunnable> {
    let mut ports = BTreeMap::new();
    for name in names {
        let number = inputs
            .ports
            .get(name)
            .copied()
            .and_then(NonZeroU16::new)
            .ok_or_else(|| Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(unit.to_owned()),
                message: format!(
                    "the workspace holds no host port for the port `{name}` of `{unit}`"
                ),
            })?;
        ports.insert(port_name(unit, name)?, number);
    }
    Ok(ports)
}

/// Returns the apps that the unit `name` depends on.
fn depends(depends_on: &[String]) -> Result<Vec<AppName>, Unrunnable> {
    depends_on.iter().map(|name| app_name(name)).collect()
}

/// The plan of a host process, the values of its variables, and what the
/// plan found about it.
struct HostApp {
    /// The plan of the process's app.
    plan: AppPlan,
    /// The values of its variables.
    vars: Vec<(String, Redacted)>,
    /// One note for each provided variable that the plan leaves unset.
    notes: Vec<ProcessNote>,
    /// What the dependency plan records of the process.
    needs: needs::UnitPlan,
}

/// Returns the plan of the host process `process`, named `name`, the
/// values of its variables, and one note for each provided variable that
/// the plan leaves unset.
fn host_app(
    inputs: &Inputs<'_>,
    name: &str,
    app: &AppName,
    process: &Process,
) -> Result<HostApp, Unrunnable> {
    if let Some(variable) = process
        .env
        .keys()
        .chain(process.ports.keys())
        .find(|variable| PHASE_SETS.contains(&variable.as_str()))
    {
        return Err(Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the process `{name}` sets {variable}, which phase gives every process from mxv's own environment"
            ),
        });
    }
    let mut vars: BTreeMap<String, Redacted> = inputs
        .caller
        .passed()
        .map(|(variable, value)| (variable.clone(), value.clone()))
        .collect();
    // The proxy's variables come first, so a variable of the manifest with
    // the same name replaces them.
    let mut proxied = inputs.urls.shared();
    if let Some(port) = &process.listen {
        proxied.extend(inputs.urls.listened(port));
    }
    for (variable, value) in proxied {
        vars.insert(variable, Redacted::new(value));
    }
    // The provided variables of the process's starmap file replace the
    // passed-through and proxy variables, and the manifest's own variables
    // below replace them.
    let provided::Provided {
        values: provided,
        skipped,
        met,
    } = provided::values(inputs, name, process)?;
    if let Some(variable) = provided
        .keys()
        .find(|variable| PHASE_SETS.contains(&variable.as_str()))
    {
        return Err(Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the starmap file of the process `{name}` provides {variable}, which phase gives every process from mxv's own environment"
            ),
        });
    }
    for (variable, value) in &provided {
        vars.insert(variable.clone(), Redacted::new(value.clone()));
    }
    for (variable, value) in &process.env {
        vars.insert(variable.clone(), value.render(inputs.ports));
    }
    // The secret and generated variables get no value here: `up` reads
    // them, and the source that adds them hands them to phase when it
    // starts the process. They replace a passed-through or proxy variable
    // of the same name, and the manifest's own variables replace them.
    let planned = secrets::planned(inputs, name, process)?;
    let secret_names = planned.names.clone();
    for variable in &secret_names {
        vars.remove(variable);
    }
    // No variable of the caller's environment whose name starts with
    // `AWS_` passes, so a process that needs a service receives only the
    // AWS variables that mxv sets here.
    let login = crate::service::Login::of(name, inputs.native.secret.as_ref());
    let serviced = inputs
        .manifest
        .service_variables(process, inputs.ports, &login);
    let mut set: BTreeSet<&str> = process
        .env
        .keys()
        .chain(process.ports.keys())
        .map(String::as_str)
        .collect();
    set.extend(serviced.keys().map(String::as_str));
    set.extend(provided.keys().map(String::as_str));
    for (variable, value) in &serviced {
        vars.insert(variable.clone(), Redacted::new(value.clone()));
    }
    let mut used: BTreeSet<&str> = process.ports.values().map(String::as_str).collect();
    used.extend(process.env.values().flat_map(|value| value.ports()));
    used.extend(process.listen.as_deref());
    if let Some(ReadyCheck::Port(port)) = process.ready.as_ref().map(|ready| &ready.check) {
        used.insert(port);
    }
    for (variable, port) in &process.ports {
        if let Some(number) = inputs.ports.get(port) {
            vars.insert(variable.clone(), Redacted::new(number.to_string()));
        }
    }
    let (source, cwd) = placed(inputs, name, process)?;
    let mut plan = AppPlan::new(
        app.clone(),
        RunnerKind::Host,
        Source::checkout(source.clone(), None),
    );
    plan.ports = app_ports(inputs, name, used)?;
    plan.depends = depends(&process.depends_on)?;
    plan.depends
        .extend(service_depends(inputs.manifest, process)?);
    let mut main = ProcessPlan::new(main_process()?, process.argv.clone());
    main.cwd = cwd;
    main.inputs = service_inputs(inputs, process);
    // Each passed-through variable that the manifest does not set is
    // optional, so the plan names the same variables whatever the caller's
    // environment holds, and the source leaves out those it lacks.
    main.optional_env = PASSED_THROUGH
        .iter()
        .filter(|name| !set.contains(**name))
        .map(|name| (*name).to_owned())
        .collect();
    // Each secret is optional in the plan, so a build, `exec` or task,
    // which receives no secret, starts without it, and `up` leaves out a
    // unit whose required secret has no value before phase starts it.
    main.optional_env.extend(secret_names.iter().cloned());
    main.env = vars
        .keys()
        .cloned()
        .chain(main.optional_env.iter().cloned())
        .collect();
    main.port = process
        .listen
        .as_deref()
        .map(|port| port_name(name, port))
        .transpose()?;
    if let Some(ready) = &process.ready {
        main.ready = Some(Probe::new(match &ready.check {
            ReadyCheck::Port(port) => ProbeCheck::tcp(port_name(name, port)?),
            ReadyCheck::Log(pattern) => ProbeCheck::log(pattern.as_str().to_owned()),
        }));
        main.ready_timeout = ready.timeout;
    }
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    plan.permissions = process
        .permissions
        .as_ref()
        .map(|permissions| app_permissions(name, permissions, &source))
        .transpose()?;
    if let Some(granted) = &mut plan.permissions {
        granted
            .connect
            .extend(service_connects(inputs.manifest, process));
        granted.secrets.extend(secret_names);
    }
    let mut notes: Vec<ProcessNote> = skipped.iter().map(provided::Skipped::note).collect();
    if process.permissions.is_some() {
        notes.extend(provided::unreachable(name, &met));
    }
    Ok(HostApp {
        plan,
        vars: vars.into_iter().collect(),
        notes,
        needs: needs::UnitPlan {
            provided: met,
            secrets: planned.received,
            declared_secrets: planned.declared,
            after: process.depends_on.clone(),
        },
    })
}

/// Returns the permissions of the app of the process `name`, whose source
/// directory is `source`: its write paths, its listen ports as phase's port
/// names and the units it connects to as app names. A process of a merged
/// manifest holds each write path other than `$STATE` as an absolute path,
/// which becomes relative to `source`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a write path is absolute and lies outside
/// `source`, such as a workspace manifest's path into another checkout
/// than the one the process runs in, or a port or unit name is not one
/// that phase accepts.
fn app_permissions(
    name: &str,
    permissions: &crate::manifest::Permissions,
    source: &Path,
) -> Result<phase::Permissions, Unrunnable> {
    let mut granted = phase::Permissions::default();
    for path in &permissions.write {
        let written = Path::new(path);
        if !written.is_absolute() {
            granted.write.insert(path.clone());
            continue;
        }
        let written = lexical(written);
        let Ok(rest) = written.strip_prefix(lexical(source)) else {
            return Err(Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(name.to_owned()),
                message: format!(
                    "the process `{name}` may write {path}, which is outside {}, the checkout it runs in",
                    source.display()
                ),
            });
        };
        if rest.as_os_str().is_empty() {
            return Err(Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(name.to_owned()),
                message: format!(
                    "the process `{name}` may write {path}, which is the whole checkout it runs in, whose `.git` a sandboxed process may only read"
                ),
            });
        }
        granted.write.insert(rest.display().to_string());
    }
    for port in &permissions.listen {
        granted.listen.insert(port_name(name, port)?);
    }
    for unit in &permissions.connect {
        granted.connect.insert(app_name(unit)?.to_string());
    }
    Ok(granted)
}

/// Returns the plan of the container `container`, named `name`, and the
/// values of its variables.
fn container_app(
    inputs: &Inputs<'_>,
    name: &str,
    app: &AppName,
    container: &Container,
) -> Result<(AppPlan, Vec<(String, Redacted)>), Unrunnable> {
    let image = ImageReference::try_from(container.image.clone()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "the image `{}` of `{name}` is not one phase runs, which is pinned by a tag other than `latest` or by an `@sha256:` digest: {error}",
            container.image
        ),
    })?;
    let mut plan = AppPlan::new(app.clone(), RunnerKind::Container, Source::image(image));
    plan.ports = app_ports(
        inputs,
        name,
        container
            .ports
            .iter()
            .map(|published| published.port.as_str()),
    )?;
    plan.depends = depends(&container.depends_on)?;
    plan.container.owner.clone_from(&container.owner);
    let mut main = ProcessPlan::new(
        main_process()?,
        container.command.clone().unwrap_or_default(),
    );
    main.env = container.env.keys().cloned().collect();
    for published in &container.ports {
        let inside = NonZeroU16::new(published.container).ok_or_else(|| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!("`{name}` publishes the container port 0"),
        })?;
        main.publish
            .insert(port_name(name, &published.port)?, inside);
    }
    for (volume, mount) in &container.volumes {
        let volume = VolumeName::try_from(volume.clone()).map_err(|error| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the volume `{volume}` of `{name}` is not a volume name phase accepts: {error}"
            ),
        })?;
        main.volumes.insert(volume, PathBuf::from(mount));
    }
    if let Some(ready) = &container.ready {
        if let ReadyCheck::Port(port) = &ready.check {
            main.ready = Some(Probe::new(ProbeCheck::tcp(port_name(name, port)?)));
        }
        main.ready_timeout = ready.timeout;
    }
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    let vars = container
        .env
        .iter()
        .map(|(variable, value)| (variable.clone(), value.clone()))
        .collect();
    Ok((plan, vars))
}

/// The environment source of a workspace's plan, which holds the value of
/// each variable that the plan names for each app. Each value comes from
/// the manifest, the port ledger, the caller's environment or the
/// workspace's service secret. The secret itself and each postgres role's
/// password derived from it are secrets, so every value stays
/// [`Redacted`] and the digest is keyed HMAC-SHA256.
#[derive(Clone, Default)]
pub(crate) struct ManifestEnvironment {
    /// The variables of each app's process, in name order.
    values: BTreeMap<AppName, Vec<(String, Redacted)>>,
}

impl EnvironmentSource for ManifestEnvironment {
    fn resolve(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Applied {
            vars: self.values.get(app).cloned().unwrap_or_default(),
        }))
    }
}

/// The resolved variables of one process.
struct Applied {
    /// The variables, in name order.
    vars: Vec<(String, Redacted)>,
}

impl AppliedEnvironment for Applied {
    fn names(&self) -> BTreeSet<String> {
        self.vars.iter().map(|(name, _)| name.clone()).collect()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        keyed_digest(key, &self.vars)
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.vars {
            if let Some(reference) = reference(name) {
                command.env(reference, value.reveal());
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        let (_, value) = self
            .vars
            .iter()
            .find(|(known, _)| known == name)
            .ok_or(io::ErrorKind::NotFound)?;
        out.write_all(value.reveal().as_bytes())
    }
}

/// Returns a digest of `vars` under `key`: HMAC-SHA256 under `key` over
/// each name and then its value, each after its length as eight big-endian
/// bytes. A value may be a secret, such as a postgres role's password, so
/// the digest resists a search for a value by anyone without the key.
fn keyed_digest(key: &[u8; 32], vars: &[(String, Redacted)]) -> [u8; 32] {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        // HMAC takes a key of any length, so this never happens.
        return [0; 32];
    };
    for (name, value) in vars {
        for bytes in [name.as_bytes(), value.reveal().as_bytes()] {
            mac.update(&(bytes.len() as u64).to_be_bytes());
            mac.update(bytes);
        }
    }
    mac.finalize().into_bytes().into()
}
