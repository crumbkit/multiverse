//! The task in a workspace's plan: [`build_with_task`] adds the app
//! [`TASK_APP`] for one task of `mxv run`, or one command of `mxv exec`, and
//! gives it the workspace's ports and the variables of its services.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use phase::{AppName, AppPlan, ProcessName, ProcessPlan, RunnerKind, Source};

use super::environment::name_variables;
use super::left_out::{LeftOut, left_out, narrowed};
use super::{Built, Inputs, TASK_APP, Unrunnable, app_name, assemble, main_process};
use crate::redacted::Redacted;
use crate::service::{Backend, Service};

#[cfg(test)]
mod tests;

/// The prefix of the variable that gives a task the host port of one of the
/// workspace's named ports.
const PORT_VARIABLE_PREFIX: &str = "MXV_PORT_";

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
    /// The secret variables that it receives, which the plan names and gives
    /// no value.
    pub(crate) secrets: &'a [String],
}

/// The plan that [`build_with_task`] returns, and the task's place in it.
pub(crate) struct BuiltTask {
    /// The plan and the values of its variables.
    pub(crate) built: Built,
    /// The app that holds the task.
    pub(crate) app: AppName,
    /// The process that runs the task.
    pub(crate) process: ProcessName,
    /// The backends that the plan leaves out, because this machine cannot
    /// start them.
    pub(crate) left_out: Vec<LeftOut>,
}

/// Returns the plan that [`build`](super::build) returns, with the app
/// [`TASK_APP`] added for `task`. It leaves out the backends that this
/// machine cannot start and that are not in `needed`, and the task still
/// receives the variables of their services. It also leaves out each host
/// process whose starmap file or binds are refused, with a note, and the task
/// still receives its ports.
///
/// # Errors
///
/// Returns the errors of [`left_out`] and [`build`](super::build).
pub(crate) fn build_with_task(
    inputs: &Inputs<'_>,
    task: &TaskEntry<'_>,
    needed: &BTreeSet<Backend>,
) -> Result<BuiltTask, Unrunnable> {
    let left_out = left_out(inputs, needed)?;
    let app = app_name(TASK_APP)?;
    let process = main_process()?;
    // The variables come from the whole manifest: a service's place among
    // the others decides its URL.
    let entry = task_app(inputs, task, app.clone(), process.clone());
    let manifest = narrowed(inputs.manifest, &left_out);
    let inputs = Inputs {
        manifest: &manifest,
        ..inputs.clone()
    };
    Ok(BuiltTask {
        built: assemble(&inputs, Some(entry))?,
        app,
        process,
        left_out,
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
pub(super) fn port_suffix(port: &str) -> String {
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
        )
        .with_prefix(inputs.manifest.mysql_prefix.as_deref());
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
    for variable in task.secrets {
        vars.remove(variable);
    }
    let mut plan = AppPlan::new(
        app,
        RunnerKind::Host,
        Source::checkout(task.root.to_path_buf(), None),
    );
    let mut main = ProcessPlan::new(process, task.argv.clone());
    main.cwd =
        (task.dir != Path::new(".") && task.dir != Path::new("")).then(|| task.dir.to_path_buf());
    name_variables(&mut main, &vars, &set, task.secrets);
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    (plan, vars.into_iter().collect())
}
