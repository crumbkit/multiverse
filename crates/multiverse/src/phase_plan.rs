//! The plan that phase runs a workspace's app from, built from the
//! workspace's manifest, its record's stable id and its ports in the port
//! ledger, and the environment source that gives each process its values.
//!
//! A unit is one entry of the manifest's `[processes.*]` table, and that is
//! the word mxv shows its users. Each unit is one phase app, named after the
//! unit, and each app has one phase process, named [`MAIN`]. A unit's
//! `depends_on` becomes its app's `depends`.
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
//! adds them hands them to phase. The plan declares every
//! variable of [`PASSED_THROUGH`] for each host process, and marks each one
//! that the manifest does not set as optional, so phase starts the process
//! without the ones that the caller's environment lacks. The plan, and its
//! digest, are therefore the same whichever shell runs `mxv up`.
//!
//! A manifest with services adds a host app for each native backend, named
//! and published as [`crate::service::Backend::app`], and the host oneshot
//! `mxv-provision`, which depends on the backends. A process that needs a
//! service depends on the service's backend and on `mxv-provision`, and
//! receives the service's variables. No variable of the caller's
//! environment whose name starts with `AWS_` is in [`PASSED_THROUGH`], so
//! such a process receives only the AWS variables that mxv sets.
//!
//! [`build_services`] plans the apps of the services alone, for an `up`
//! that selects the services and no unit.
//!
//! [`build_with_task`] adds one more host app, [`TASK_APP`], which only
//! `mxv run` asks for, so the plan of `mxv up` never holds a task. That plan
//! leaves out each host process whose starmap file or binds are refused,
//! because the task neither starts it nor receives anything from it.

use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::time::Duration;

use phase::{AppName, AppPlan, Plan, PortName, ProcessName, WorkspaceId};

use crate::manifest::{Manifest, Process};
use crate::name::WorkspaceName;
use crate::needs;
use crate::paths::lexical;
use crate::printable::in_quotes;
use crate::record::Workspace;
use crate::redacted::Redacted;
use crate::runs::ProcessNote;

mod caller;
mod environment;
mod host_app;
mod left_out;
mod native;
pub(crate) mod provided;
pub(crate) mod secrets;
mod services;
mod task_app;
#[cfg(test)]
mod tests;
mod unrunnable;

pub use caller::{CallerEnvironment, PASSED_THROUGH, PHASE_SETS};
pub(crate) use environment::{ManifestEnvironment, ProxyUrls};
#[cfg(test)]
use environment::{keyed_digest, name_variables};
use host_app::host_app;
pub(crate) use left_out::LeftOut;
pub(crate) use native::{LookedUp, Native, mysql_client, psql};
pub(crate) use services::service_app_names;
use services::service_apps;
pub(crate) use services::{BACKEND_READY_TIMEOUT, PROVISION_TIMEOUT, build_services};
pub(crate) use task_app::{BuiltTask, TaskEntry, build_with_task};
pub use unrunnable::{
    BindTarget, MissingRepo, NeedTarget, ProvidedBind, RefusedBind, RefusedBinds, Unrunnable,
    UnrunnableKind,
};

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
            mirror: mirrors
                .and_then(|mirrors| checkout.mirror().strip_prefix(mirrors).ok())
                .map_or(CheckoutMirror::Elsewhere, |key| {
                    CheckoutMirror::Key(key.to_path_buf())
                }),
        })
        .collect()
}

/// The name of the one process of each unit's app.
pub const MAIN: &str = "main";

/// The name of the app that holds a task while `mxv run` runs it. It starts
/// with [`crate::service::RESERVED_PREFIX`], so no unit of a manifest can
/// have it.
pub(crate) const TASK_APP: &str = "mxv-task";

/// The plan of a workspace's app and the values of each app's variables.
pub(crate) struct Built {
    /// The plan.
    pub(crate) plan: Plan,
    /// The values that each app's process receives.
    pub(crate) environment: ManifestEnvironment,
    /// What the plan found about each unit, by unit name, such as the
    /// provided variables it left unset.
    pub(crate) notes: BTreeMap<String, Vec<ProcessNote>>,
    /// A warning for each extension of the host's PostgreSQL that a service
    /// names and that has a known fault, which `up` shows with the server.
    pub(crate) extension_notes: Vec<ProcessNote>,
    /// The dependency plan of the units, which passed every check of
    /// [`crate::needs::check`], boxed so that the plan stays small.
    pub(crate) needs: Box<needs::Plan>,
}

/// What [`build`] builds the plan from.
#[derive(Clone)]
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
    /// manifest and its `AGENTS.md`, or `None` when the plan is built without
    /// a workspace on disk.
    pub(crate) workspace_dir: Option<&'a Path>,
    /// The workspace's host ports, by port name.
    pub(crate) ports: &'a BTreeMap<String, u16>,
    /// How long a process gets after its stop signal.
    pub(crate) grace: Duration,
    /// The caller's environment.
    pub(crate) caller: &'a CallerEnvironment,
    /// The command that starts mxv's own apps, such as the mxv program and
    /// `phase`, or `None` when it is unknown. `mxv-provision` adds
    /// `provision` and the resources as one JSON argument. A manifest with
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

/// Returns the first of `roots` that holds the absolute directory `cwd`, and the
/// rest of the path below it. `api/../web` in the workspace manifest runs in the
/// checkout `web`, so the path is resolved before its root is chosen.
pub(crate) fn root_of<'r>(roots: &'r [PathBuf], cwd: &Path) -> Option<(&'r Path, PathBuf)> {
    let cwd = lexical(cwd);
    roots.iter().find_map(|root| {
        let rest = cwd.strip_prefix(lexical(root)).ok()?;
        Some((root.as_path(), rest.to_path_buf()))
    })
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
    root_of(&inputs.roots, &process.cwd)
        .map(|(root, rest)| (root.to_path_buf(), relative(&rest)))
        .ok_or_else(|| Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the process `{name}` runs in {}, which is in none of the workspace's checkouts",
                crate::printable::path_in_quotes(&process.cwd)
            ),
        })
}

/// Returns the plan of every process of `inputs.manifest`,
/// and the values of their variables.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a unit's name is not an app name or the apps
/// break one of phase's plan rules.
pub(crate) fn build(inputs: &Inputs<'_>) -> Result<Built, Unrunnable> {
    assemble(inputs, None)
}

/// Returns the plan of the units of `inputs.manifest` and `extra`, and the
/// values of their variables. With `extra`, the app of a task, it leaves out
/// each host process that [`UnrunnableKind::is_of_a_starmap_file`] covers.
fn assemble(
    inputs: &Inputs<'_>,
    extra: Option<(AppPlan, Vec<(String, Redacted)>)>,
) -> Result<Built, Unrunnable> {
    let mut apps = Vec::new();
    let mut values = BTreeMap::new();
    let mut compared = BTreeMap::new();
    let mut hidden = native::own_secrets(inputs);
    let mut notes: BTreeMap<String, Vec<ProcessNote>> = BTreeMap::new();
    let mut left = Vec::new();
    let mut dependencies = needs::Plan {
        known: provided::known(inputs),
        ..needs::Plan::default()
    };
    for (plan, vars) in service_apps(inputs)? {
        values.insert(plan.name.clone(), vars);
        apps.push(plan);
    }
    let mut refused_binds = Vec::new();
    for app in inputs.manifest.units_in_order() {
        let name = app.to_string();
        let Some(process) = inputs.manifest.processes.get(&app) else {
            continue;
        };
        let host = match host_app(inputs, &app, process) {
            Err(why) if extra.is_some() && why.kind.is_of_a_starmap_file() => {
                notes.insert(name, vec![left_out::process_note(&app)]);
                left.push(app);
                continue;
            }
            Err(Unrunnable {
                kind: UnrunnableKind::ProvidedUnknown(binds),
                ..
            }) => {
                refused_binds.extend(binds.iter().cloned());
                continue;
            }
            host => host?,
        };
        if !host.notes.is_empty() {
            notes.insert(name.clone(), host.notes);
        }
        dependencies.units.insert(name, host.needs);
        compared.insert(app.clone(), host.compared);
        hidden.extend(host.hidden);
        apps.push(host.plan);
        values.insert(app, host.vars);
    }
    if let Some(error) = provided::refusal(refused_binds) {
        return Err(error);
    }
    left_out::forget_processes(&left, &mut apps, &mut dependencies);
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
    let environment = ManifestEnvironment {
        values,
        compared,
        hidden,
    };
    finish(inputs, apps, environment, notes, dependencies)
}

/// Returns the plan of `apps`, whose variables' values `environment` holds,
/// with the notes `notes`, the dependency plan `dependencies` and the
/// warnings about the extensions of the host's PostgreSQL.
fn finish(
    inputs: &Inputs<'_>,
    apps: Vec<AppPlan>,
    environment: ManifestEnvironment,
    notes: BTreeMap<String, Vec<ProcessNote>>,
    dependencies: needs::Plan,
) -> Result<Built, Unrunnable> {
    let plan = Plan::new(inputs.workspace.clone(), inputs.id.clone(), apps).map_err(|error| {
        Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: None,
            message: format!("phase cannot run the manifest: {error}"),
        }
    })?;
    Ok(Built {
        plan,
        environment,
        notes,
        extension_notes: inputs.native.extension_notes(),
        needs: Box::new(dependencies),
    })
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
            "{name_q} is not a name phase can run, which holds 1 to 64 lowercase letters, digits, '-' and '_' and starts with a letter or a digit: {error}",
            name_q = in_quotes(name)
        ),
    })
}

/// Returns the phase port name of the port `port` of `unit`.
fn port_name(unit: &str, port: &str) -> Result<PortName, Unrunnable> {
    PortName::try_from(port.to_owned()).map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(unit.to_owned()),
        message: format!(
            "the port {} of `{unit}` is not a port name phase accepts: {error}",
            in_quotes(port)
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
