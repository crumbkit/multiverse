//! Stops and removes the containers of an app: the one that a start
//! replaces, those of a start that failed, and those that `down` stops.
//!
//! When a docker command fails after some containers started, `start`
//! removes those containers, and reports each container that it created
//! and each that Docker no longer has, so the run record names every
//! container that may still run.
//!
//! `stop` takes the containers in reverse of the record's order, which is
//! dependency order. It finds each container by its recorded id, or by its
//! name when the record holds no id yet, and acts on it only when its
//! labels name the workspace, app and process. It turns off the
//! container's restart policy and reads its status again. It stops a
//! running or paused container with the stop signal that the compose file
//! set, waits the container's stop grace or until the deadline, whichever
//! comes first, removes it, and checks that docker no longer has it. It
//! removes any other container at once. A failure on one container is that
//! container's result, and `stop` goes on to the next. It then removes the
//! app's leftover volume-owner helpers.
//!
//! Every removal of a container, in `stop`, in the replacement of a
//! container by `start` and in the clean-up after a failed start, removes
//! the container's anonymous volumes with it. docker makes one for each
//! `VOLUME` path of the image, and nothing records it, so it would
//! otherwise stay behind. The workspace's named volumes stay.

use std::time::{Duration, Instant};

use crate::cancel::Cancel;
use crate::engine::container::names::{self, Scope};
use crate::engine::container::objects::{
    self, Inspected, inspect_id, inspect_named, no_restart, reinspect, remove, stop, stop_until,
};
use crate::engine::container::runner::{Halt, docker_error, halt, left};
use crate::engine::container::{ContainerError, app};
use crate::engine::containers::{ContainerStopped, ContainersStarted};
use crate::error::PhaseError;
use crate::name::ProcessName;
use crate::plan::AppPlan;
use crate::plan::restart::DEFAULT_STOP_GRACE;
use crate::record::run::ContainerEntry;

/// Returns the stop grace of `container`, as it was created with, or
/// Docker's default.
pub(super) fn own_grace(container: &crate::engine::container::OwnedContainer) -> Duration {
    objects::stop_timeout(container).map_or(DEFAULT_STOP_GRACE, Duration::from_secs)
}

/// Turns off Docker's restart policy of `container` and returns the
/// container as docker then has it, or `None` when docker no longer has it.
/// Docker restarts no container after this, so a container that crashes in
/// a loop holds still for its stop, and its status is current.
fn settle(
    container: &crate::engine::container::OwnedContainer,
) -> Result<Option<Inspected>, ContainerError> {
    let updated = no_restart(container);
    settled(updated, reinspect(container)?, |fresh| fresh.state.runs())
}

/// Returns `fresh`, the container as docker has it after `updated`, the
/// update of its restart policy. Docker refuses to update a container that
/// has stopped, such as one between two restarts, and `docker rm --force`
/// removes that container anyway, so a refused update fails only while the
/// container runs, as `runs` tells.
pub(super) fn settled<T>(
    updated: Result<(), ContainerError>,
    fresh: Option<T>,
    runs: impl Fn(&T) -> bool,
) -> Result<Option<T>, ContainerError> {
    match (updated, fresh) {
        (Err(error), Some(fresh)) if runs(&fresh) => Err(error),
        (_, fresh) => Ok(fresh),
    }
}

/// Stops and removes the container `inspected`, which waits `grace` after
/// its stop signal. phase first turns off its restart policy and reads its
/// status again. A running or paused container gets its stop signal and
/// its grace. Any other container, such as one that Docker was restarting,
/// is removed at once, because `docker stop` would first wait out Docker's
/// restart delay. docker removes the container's anonymous volumes with
/// it, the ones it made for its image's `VOLUME` paths, which nothing else
/// records. Its named volumes stay.
fn discard(inspected: &Inspected, grace: Duration) -> Result<(), ContainerError> {
    let Some(fresh) = settle(&inspected.container)? else {
        return Ok(());
    };
    if fresh.state.runs() {
        stop(&fresh.container, grace)?;
    }
    remove(fresh.container)
}

/// Stops and removes the container `inspected` as [`discard`] does, and
/// stops waiting for docker once `cancel` is set.
pub(super) fn discard_until(
    inspected: &Inspected,
    grace: Duration,
    cancel: &Cancel,
) -> Result<(), Halt> {
    let Some(fresh) = settle(&inspected.container).map_err(|error| halt(&error))? else {
        return Ok(());
    };
    if fresh.state.runs() {
        stop_until(&fresh.container, grace, cancel).map_err(|error| halt(&error))?;
    }
    remove(fresh.container).map_err(|error| halt(&error))
}

/// Stops and removes each container of `started`, after a failure ended
/// the start, and returns the processes whose container docker no longer
/// has. A container that is still there is left for `down` and `sweep`,
/// which find it by its recorded id or its name.
pub(super) fn clean_up(
    scope: &Scope,
    app: &AppPlan,
    started: &ContainersStarted,
) -> Vec<ProcessName> {
    let mut removed = Vec::new();
    for container in &started.containers {
        let (Ok(service), Ok(id)) = (
            app::service(app, &container.process),
            names::ContainerId::new(container.id.as_str()),
        ) else {
            continue;
        };
        let gone = match inspect_id(scope, &service, &id) {
            Ok(None) => true,
            Ok(Some(inspected)) => {
                discard(&inspected, Duration::ZERO).is_ok()
                    && matches!(reinspect(&inspected.container), Ok(None))
            }
            Err(_) => false,
        };
        if gone {
            removed.push(container.process.clone());
        }
    }
    removed
}

/// Stops and removes the container of `entry` in `scope`, as the module
/// docs say, within `deadline`.
pub(super) fn stop_one(
    scope: &Scope,
    entry: &ContainerEntry,
    deadline: Instant,
) -> Result<ContainerStopped, PhaseError> {
    let Ok(service) = names::ServiceName::new(entry.process.as_str()) else {
        return Ok(ContainerStopped::Unstoppable);
    };
    let found = match &entry.id {
        Some(id) => match names::ContainerId::new(id.as_str()) {
            Ok(id) => inspect_id(scope, &service, &id),
            Err(_) => return Ok(ContainerStopped::Unstoppable),
        },
        None => inspect_named(scope, &service),
    };
    let inspected = match found {
        Ok(Some(inspected)) => inspected,
        Ok(None) => return Ok(ContainerStopped::AlreadyGone),
        // A container that holds the name without the scope's labels is
        // another program's, so the one that the record names is gone. A
        // container that the record names by id and that lacks the labels
        // is left alone, and stays recorded.
        Err(ContainerError::Foreign { .. }) if entry.id.is_none() => {
            return Ok(ContainerStopped::AlreadyGone);
        }
        Err(ContainerError::Foreign { .. }) => return Ok(ContainerStopped::Unstoppable),
        Err(error) => return Err(docker_error(&error)),
    };
    discard(
        &inspected,
        own_grace(&inspected.container).min(left(deadline)),
    )
    .map_err(|error| docker_error(&error))?;
    match reinspect(&inspected.container) {
        Ok(None) => Ok(ContainerStopped::Stopped),
        Ok(Some(_)) | Err(ContainerError::Foreign { .. }) => Ok(ContainerStopped::Unstoppable),
        Err(error) => Err(docker_error(&error)),
    }
}
