//! The services of a task: `mxv run` starts those that are stopped before it
//! runs the task, and `mxv exec` names them and starts nothing.
//!
//! The start is the one of `mxv up` with only the names of mxv's own apps,
//! which plans no process and no container of the manifest. So it asks no
//! question about a grant or a secret, runs no build and syncs no proxy. The
//! warnings about the manifest stay with `mxv up`, and a run that starts
//! services says so in one line on standard error.
//!
//! The services start before mxv asks deadband for the task's place, because
//! mxv lowers its own priority once it has the place, and the servers would
//! inherit that. They are ordinary units of phase's run record, so the end of
//! the task leaves them running until `mxv down`.
//!
//! An mxv that `SIGKILL` ends while `mxv-provision` runs leaves it running,
//! for at most its own deadline of 110 seconds. A run in that time fails with
//! `mxv::process::unstoppable`, as `mxv up` does, and a run after it works.

use crumbkit::Call;
use multiverse::phase::{Pending, PendingWhy};
use multiverse::{Manifest, PROVISION_APP, WorkspaceLock, in_quotes};

use super::Context;
use super::building::{Building, Interrupted};
use super::up::start;
use crate::environment::Environment;
use crate::run_failures::hints::joined;

/// Starts the services of `manifest` for the task `task` when `pending`, what
/// a start would change, names any, waits until they are ready, and returns
/// the signal that arrived meanwhile. After a signal or a failure, what this
/// start began is stopped and the task must not run.
pub(crate) fn start_services(
    environment: &Environment,
    context: &mut Context,
    lock: &WorkspaceLock,
    manifest: &Manifest,
    pending: &[Pending],
    task: &str,
) -> Result<Result<(), Interrupted>, crumbkit::Error> {
    if pending.is_empty() {
        return Ok(Ok(()));
    }
    crate::notice(&start_line(pending, task));
    context.processes = manifest.service_apps();
    let started = started(environment, context, lock, manifest);
    if started.is_err() {
        crate::notice(&format!(
            "the task {} did not run, because its services did not start",
            in_quotes(task)
        ));
    }
    started
}

/// Starts the context's processes, which are mxv's own apps, and returns the
/// signal that arrived before they had all started.
fn started(
    environment: &Environment,
    context: &mut Context,
    lock: &WorkspaceLock,
    manifest: &Manifest,
) -> Result<Result<(), Interrupted>, crumbkit::Error> {
    let mut building = Building::new(environment);
    let passed = match building.build(context, lock, manifest)? {
        Ok(passed) => passed,
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let names = context.processes.clone();
    let rows = start(context, passed, manifest, &names, &["up"]);
    building.started_for_task(rows.map(drop))
}

/// Says in one line on standard error which backends of the workspace
/// `workspace` are stopped, as `pending` names them, and which command starts
/// them. It says nothing when each one runs.
pub(crate) fn name_stopped(workspace: &str, pending: &[Pending]) {
    if let Some(line) = stopped_line(workspace, pending) {
        crate::notice(&line);
    }
}

/// Returns the names of the apps of `pending` that would start for `why`.
fn named(pending: &[Pending], why: PendingWhy) -> Vec<&str> {
    pending
        .iter()
        .filter(|pending| pending.why == why)
        .map(|pending| pending.app.as_str())
        .collect()
}

/// Returns the line that says what a run starts and restarts for `task`,
/// without the full stop.
fn start_line(pending: &[Pending], task: &str) -> String {
    let starting = joined(&named(pending, PendingWhy::Start));
    let restarting = joined(&named(pending, PendingWhy::Restart));
    // A backend that restarts leaves the provisioning to run again, so a
    // restart always comes with a start.
    let doing = if restarting.is_empty() {
        format!("starting {starting}")
    } else {
        format!("restarting {restarting}, whose settings changed, and starting {starting}")
    };
    format!(
        "{doing} for the task {}; the services run until `mxv down`",
        in_quotes(task)
    )
}

/// Returns the line that names the stopped backends of `pending`, without the
/// full stop, or `None` when each one runs. It leaves out the provisioning,
/// which finishes and so never counts as running.
fn stopped_line(workspace: &str, pending: &[Pending]) -> Option<String> {
    let mut stopped = named(pending, PendingWhy::Start);
    stopped.retain(|app| *app != PROVISION_APP);
    let first = stopped.first()?;
    // The backends start together, so the name of one starts them all.
    let up = crate::calls::ticked(
        &Call::new(&["up"])
            .value("workspace", workspace)
            .value("processes", *first),
    );
    let (are, them) = if stopped.len() == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    Some(format!(
        "{} {are} not running, and `mxv exec` starts no services; {up} starts {them}",
        joined(&stopped)
    ))
}
