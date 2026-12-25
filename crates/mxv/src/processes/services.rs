//! The services of a task: `mxv run` starts those that are stopped before it
//! runs the task, and `mxv exec` and `mxv run --no-services` name them and
//! start nothing.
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
//!
//! A run that starts or restarts PostgreSQL also warns of an extension with a
//! known fault, as `mxv up` does. A run that finds the server running does not,
//! so a repeated test run stays quiet.
//!
//! A service that this machine cannot start, such as one whose program is not
//! on `PATH`, stops only the tasks that receive it. The start leaves it out
//! with a warning, and `mxv exec` and `mxv run --no-services` warn and run.

use crumbkit::Call;
use multiverse::phase::{AppName, Pending, PendingWhy};
use multiverse::{Manifest, PreparedTask, WorkspaceLock, in_quotes};

use super::Context;
use super::building::{Building, Built, Interrupted};
use super::started::{Starter, secret_failure};
use super::up::start;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::run_failures::hints::joined;

/// Starts the services of `manifest` for the task `task`, planned as
/// `prepared`, when a start would change any, waits until they are ready, and
/// returns the signal that arrived meanwhile. After a signal or a failure,
/// what this start began is stopped and the task must not run. It leaves out,
/// with a warning, each service that this machine cannot start and that the
/// task does not receive.
pub(crate) fn start_services(
    environment: &Environment,
    context: &mut Context,
    lock: &WorkspaceLock,
    manifest: &Manifest,
    prepared: &PreparedTask<'_>,
    task: &str,
) -> Result<Result<(), Interrupted>, crumbkit::Error> {
    let pending = &prepared.pending().map_err(MxvFailure::from)?;
    if pending.is_empty() {
        return Ok(Ok(()));
    }
    crate::notice(&start_line(context.workspace.name.as_str(), pending, task));
    crate::warn(&prepared.outdated_extensions(pending));
    // The names say which backends must start. The others start with them.
    context.processes = prepared
        .backends()
        .iter()
        .map(ToString::to_string)
        .collect();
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
    let mut building = Building::new(environment, context);
    let passed = match building.build(context, lock, manifest)? {
        Ok(Built::Passed(passed)) => passed,
        // mxv's own apps read no secret, so the builds refuse none of them.
        Ok(Built::Refused { withheld, .. }) => {
            return match withheld.into_iter().next() {
                Some(failure) => Err(secret_failure(context, failure, false).into()),
                None => Ok(Ok(())),
            };
        }
        Err(interrupted) => return Ok(Err(interrupted)),
    };
    let rows = start(
        context,
        passed,
        manifest,
        &manifest.service_apps(),
        Starter::Run,
    );
    building.started_for_task(rows.map(drop))
}

/// Warns on standard error of each service that the task `prepared` receives
/// and that this machine cannot start, for a caller that starts none.
pub(crate) fn warn_left_out(prepared: &PreparedTask<'_>) {
    crate::warn(prepared.left_out());
}

/// Says in one line on standard error that the backends `stopped` of the
/// workspace `workspace` are not running, that `command`, such as `mxv exec`,
/// starts none, and which command does. It says nothing when `stopped` is
/// empty.
pub(crate) fn name_stopped(command: &'static str, workspace: &str, stopped: &[AppName]) {
    let stopped: Vec<&str> = stopped.iter().map(AppName::as_str).collect();
    let Some(first) = stopped.first() else {
        return;
    };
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
    crate::notice(&format!(
        "{} {are} not running, and `{command}` starts no services; {up} starts {them}",
        joined(&stopped)
    ));
}

/// Returns the names of the apps of `pending` that would start for `why`.
fn named(pending: &[Pending], why: PendingWhy) -> Vec<&str> {
    pending
        .iter()
        .filter(|pending| pending.why == why)
        .map(|pending| pending.app.as_str())
        .collect()
}

/// Returns the line that says what a run restarts, waits for and starts for
/// `task` in the workspace `workspace`, and which command stops it, without
/// the full stop.
fn start_line(workspace: &str, pending: &[Pending], task: &str) -> String {
    let phrase = |why, before: &str, after: &str| {
        let apps = named(pending, why);
        (!apps.is_empty()).then(|| format!("{before} {}{after}", joined(&apps)))
    };
    let doing: Vec<String> = [
        phrase(
            PendingWhy::Restart,
            "restarting",
            ", whose settings changed",
        ),
        phrase(PendingWhy::Wait, "waiting for", ", which is still starting"),
        phrase(PendingWhy::Start, "starting", ""),
    ]
    .into_iter()
    .flatten()
    .collect();
    let doing = match doing.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{}, and {last}", rest.join(", ")),
        None => String::new(),
    };
    let down = crate::calls::ticked(&Call::new(&["down"]).value("workspace", workspace));
    format!(
        "{doing} for the task {}; the services run until {down}",
        in_quotes(task)
    )
}
