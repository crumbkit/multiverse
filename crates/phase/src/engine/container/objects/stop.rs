//! Stops and removes a container that phase owns: its stop timeout, the end
//! of its restart policy, `docker stop` and `docker rm`. Each takes the
//! handle that proves that the container's labels were checked.

use std::time::Duration;

use crate::cancel::Cancel;
use crate::engine::container::ContainerError as Error;
use crate::engine::container::command::{DOCKER_DEADLINE, quick, run, run_until};
use crate::engine::container::compose::ComposeEnv;
use crate::engine::container::objects::OwnedContainer;
#[cfg(doc)]
use crate::engine::container::objects::container_format;

/// Returns the seconds that `docker stop` waits after the stop signal for
/// `container`, as it was created with, or `None` when it has Docker's
/// default or docker does not say.
///
/// Docker omits `StopTimeout` from a container's config when it was
/// created without one, and a template that names the missing key as a
/// field fails, so the shared [`container_format`] leaves it out. This
/// reads the one key through `index`, which prints `null` for a missing
/// key, and never the rest of the config, which holds the container's
/// environment values.
pub(crate) fn stop_timeout(container: &OwnedContainer) -> Option<u64> {
    let finished = quick(
        [
            "container",
            "inspect",
            "--format",
            STOP_TIMEOUT_FORMAT,
            "--",
            container.id.as_str(),
        ],
        "container inspect",
    )
    .ok()?;
    if !finished.status.success() {
        return None;
    }
    stop_timeout_of(&finished.stdout)
}

/// The Go template of `docker container inspect` that prints a
/// container's `StopTimeout` as JSON, or `null` when it has none.
pub(in crate::engine::container) const STOP_TIMEOUT_FORMAT: &str =
    "{{json (index .Config \"StopTimeout\")}}";

/// Returns the `StopTimeout` that docker printed with
/// [`STOP_TIMEOUT_FORMAT`] in `printed`.
pub(in crate::engine::container) fn stop_timeout_of(printed: &str) -> Option<u64> {
    serde_json::from_str::<Option<u64>>(printed.trim()).ok()?
}

/// Stops `container` with SIGTERM, then SIGKILL after `grace`. A container
/// that docker no longer has counts as stopped.
///
/// # Errors
///
/// Returns the errors of `docker version` and [`Error::Failed`].
pub(crate) fn stop(container: &OwnedContainer, grace: Duration) -> Result<(), Error> {
    let seconds = stop_seconds(grace);
    let stopped = run(
        stop_args(seconds, container),
        ComposeEnv,
        "stop",
        Duration::from_secs(seconds) + DOCKER_DEADLINE,
    )?;
    if !stopped.missing() {
        stopped.checked("stop", Some(container.service.as_str()))?;
    }
    Ok(())
}

/// Stops `container` as [`stop`] does, and stops waiting for docker with
/// [`Error::Cancelled`] once `cancel` is set.
///
/// # Errors
///
/// Returns the errors of [`stop`] and [`Error::Cancelled`].
pub(crate) fn stop_until(
    container: &OwnedContainer,
    grace: Duration,
    cancel: &Cancel,
) -> Result<(), Error> {
    let seconds = stop_seconds(grace);
    let stopped = run_until(
        stop_args(seconds, container),
        "stop",
        Duration::from_secs(seconds) + DOCKER_DEADLINE,
        cancel,
    )?;
    if !stopped.missing() {
        stopped.checked("stop", Some(container.service.as_str()))?;
    }
    Ok(())
}

/// Returns the whole seconds that `docker stop --time` gives a container
/// for `wait`: `wait` rounded up, and at least one second, so a wait under
/// a second never stops the container at once.
pub(crate) fn stop_seconds(wait: Duration) -> u64 {
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    seconds.max(1)
}

/// Turns off Docker's restart policy of `container`, so Docker does not
/// restart it while phase stops and removes it. A container that docker
/// no longer has needs nothing.
///
/// # Errors
///
/// Returns the errors of `docker version` and [`Error::Failed`].
pub(crate) fn no_restart(container: &OwnedContainer) -> Result<(), Error> {
    let updated = quick(
        ["update", "--restart", "no", "--", container.id.as_str()],
        "update",
    )?;
    if !updated.missing() {
        updated.checked("update", Some(container.service.as_str()))?;
    }
    Ok(())
}

/// Returns the arguments of `docker stop` of `container` that waits
/// `seconds` after the stop signal.
fn stop_args(seconds: u64, container: &OwnedContainer) -> [String; 5] {
    [
        "stop".to_owned(),
        "--time".to_owned(),
        seconds.to_string(),
        "--".to_owned(),
        container.id.as_str().to_owned(),
    ]
}

/// Returns the arguments of the `docker rm` of the container `id`, which
/// removes its anonymous volumes with it. A named volume stays.
pub(crate) fn rm_args(id: &str) -> Vec<&str> {
    vec!["rm", "--force", "--volumes", "--", id]
}

/// Removes `container` and its anonymous volumes. Its named volumes
/// always stay. A container that docker no longer has counts as removed.
///
/// # Errors
///
/// Returns the errors of `docker version` and [`Error::Failed`].
pub(crate) fn remove(container: OwnedContainer) -> Result<(), Error> {
    let removed = quick(rm_args(container.id.as_str()), "rm")?;
    if !removed.missing() {
        removed.checked("rm", Some(container.service.as_str()))?;
    }
    Ok(())
}
