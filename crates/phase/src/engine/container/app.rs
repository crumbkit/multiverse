//! phase's compose project of one container app: its names, the Docker
//! objects that it creates, and its compose file.
//!
//! Each container app of a plan is one compose project, and each of its
//! processes is one service of the project, whose container is named
//! `<project>.<process>` (see [`Scope`]). Every container runs the app's
//! image on Docker's default bridge network, with `network_mode: bridge`,
//! so Compose creates no network, and publishes the app's named ports on
//! 127.0.0.1. The workspace's volumes, named in a process's `volumes` and
//! in the app's cache volumes, are created by phase before `docker compose
//! up` and declared `external`, because every app of the workspace may
//! mount them. The app's bind mounts, run-as user, stop signal, stop grace
//! and restart policy apply to every process.
//!
//! The compose file holds no value of a variable, and the plan hash of a
//! process's container holds only a keyed digest of the values of its
//! variables that are not secrets (see [`plan_hash`]). Each variable that a
//! process receives refers to a variable of the `docker compose up` child,
//! `MXV_ENV_<service>_<variable>`, where `<service>` is the process's
//! position in the app and `<variable>` the variable's position in the
//! process's variables in name order. [`reference()`] returns that name, and
//! only that service's child receives the values.
//!
//! A variable that the app's permissions name as a secret reaches the
//! container as a file in a tmpfs at `/run/secrets` (decision P3), and its
//! name never appears in the service's `environment`. The service of a
//! process that receives such a file mounts the tmpfs and starts through
//! phase's wrapper, which waits for the files, as [`super::secrets`] says.
//! [`file_secrets`] returns the names that `up` writes after the container
//! starts. The service carries the label `mxv.secrets=files`, which
//! `status` and the rewrite of a running container's files read, and
//! Docker's `no` restart policy, because a Docker restart empties the
//! tmpfs. A process whose plan sets [`SecretDelivery::Env`] receives its
//! secrets through private references like its other variables instead.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io;

use serde_json::Value;

use crate::engine::container::compose::variable_of;
use crate::engine::container::names::{Scope, ServiceName, VolumeKey};
use crate::engine::containers::ContainerObjects;
use crate::engine::run::order::sorted;
use crate::env::{AppliedEnvironment, DigestKey, EnvDigest};
use crate::error::{NotRunnable, PhaseError};
use crate::name::{ProcessName, VolumeName};
use crate::plan::{AppPlan, ProcessKind, ProcessPlan, SecretDelivery, digest};
use crate::record::run::{PlanHash, VolumeLifetime};
use crate::record::{DockerName, MOST_DOCKER_NAME_BYTES};

mod compose_file;
#[cfg(test)]
mod tests;

pub(crate) use self::compose_file::{compose_file, for_environment, present_file_secrets};

/// The value of the label [`Label::Secrets`] of a container whose process
/// receives secret files, which `status` reads to tell a container that
/// waits for its files after a restart from one that runs, and which a
/// rewrite of the files reads to tell a container that has the tmpfs from
/// one that must be replaced.
///
/// [`Label::Secrets`]: crate::engine::container::names::Label::Secrets
pub(crate) const SECRET_FILES: &str = "files";

/// Returns the service of `process`, whose name follows the same rule.
pub(crate) fn service(app: &AppPlan, process: &ProcessName) -> Result<ServiceName, PhaseError> {
    ServiceName::new(process.as_str()).map_err(|_| PhaseError::ProcessUnstartable {
        app: app.name.clone(),
        process: process.clone(),
        reason: "the process's name is not a compose service name".to_owned(),
    })
}

/// Returns the key of the workspace's volume `volume`, whose name follows
/// the same rule.
fn volume_key(volume: &VolumeName) -> VolumeKey {
    VolumeKey::of(volume)
}

/// Returns the variables of `process` that reach its container's
/// environment, in name order: those that the plan names and the app's
/// permissions do not name as secrets, and the secrets too when the
/// process receives them through its environment.
fn variables<'p>(app: &AppPlan, process: &'p ProcessPlan) -> impl Iterator<Item = &'p String> {
    let secrets_too = process.secret_delivery == SecretDelivery::Env;
    process
        .env
        .iter()
        .filter(move |name| secrets_too || !app.is_secret(name))
}

/// Returns the variables of `process` that phase writes as files into its
/// container's `/run/secrets`, in name order: those that the plan names
/// and the app's permissions name as secrets, unless the process receives
/// them through its environment.
pub(crate) fn file_secrets<'p>(
    app: &'p AppPlan,
    process: &'p ProcessPlan,
) -> impl Iterator<Item = &'p String> {
    let files = process.secret_delivery == SecretDelivery::File;
    process
        .env
        .iter()
        .filter(move |name| files && app.is_secret(name))
}

/// Returns the name of the variable of the `docker compose up` child of
/// `process` that holds the value of its variable `name`, or `None` when
/// the variable does not reach the container.
pub(crate) fn reference(app: &AppPlan, process: &ProcessName, name: &str) -> Option<String> {
    let (service, plan) = app
        .processes
        .iter()
        .enumerate()
        .find(|(_, plan)| &plan.name == process)?;
    let variable = variables(app, plan).position(|known| known == name)?;
    Some(variable_of(service, variable))
}

/// Returns the name of every variable of a `docker compose up` child that
/// the compose file of `app` refers to, for every process. A child removes
/// each of them from what it inherits, and then sets the ones of its own
/// process, so Compose reads no inherited value under one of these names.
pub(crate) fn references(app: &AppPlan) -> Vec<String> {
    app.processes
        .iter()
        .enumerate()
        .flat_map(|(service, process)| {
            variables(app, process)
                .enumerate()
                .map(move |(variable, _)| variable_of(service, variable))
        })
        .collect()
}

/// Returns the workspace's volumes that `process` of `app` mounts: its
/// own and the app's cache volumes.
fn mounted<'p>(
    app: &'p AppPlan,
    process: &'p ProcessPlan,
) -> impl Iterator<Item = (&'p VolumeName, &'p std::path::PathBuf)> {
    process.volumes.iter().chain(&app.container.caches)
}

/// Returns the workspace's volumes that `app` mounts, by key, in name
/// order.
pub(crate) fn volume_keys(app: &AppPlan) -> Vec<VolumeKey> {
    let keys: std::collections::BTreeSet<VolumeKey> = app
        .processes
        .iter()
        .flat_map(|process| mounted(app, process))
        .map(|(volume, _)| volume_key(volume))
        .collect();
    keys.into_iter().collect()
}

/// Returns the workspace's volumes that the processes of `app` that
/// `names` names mount, by key, in name order.
pub(crate) fn process_volume_keys(
    app: &AppPlan,
    names: &[ProcessName],
) -> std::collections::BTreeSet<VolumeKey> {
    app.processes
        .iter()
        .filter(|process| names.contains(&process.name))
        .flat_map(|process| mounted(app, process))
        .map(|(volume, _)| volume_key(volume))
        .collect()
}

/// Returns why phase cannot run `process` of the container app `app` yet,
/// if it cannot.
fn runnable(app: &AppPlan, process: &ProcessPlan) -> Result<(), PhaseError> {
    let refuse = |reason| {
        Err(PhaseError::NotRunnable {
            app: app.name.clone(),
            reason,
        })
    };
    if let ProcessKind::Oneshot { .. } = process.kind {
        return refuse(NotRunnable::Oneshot);
    }
    if process.cwd.is_some() {
        return refuse(NotRunnable::ContainerWorkingDirectory);
    }
    Ok(())
}

/// Returns `text` as a Docker name, or the failure of `process` of `app`
/// whose name it is.
fn docker_name(app: &AppPlan, process: &ProcessName, text: &str) -> Result<DockerName, PhaseError> {
    text.parse().map_err(|_| PhaseError::ProcessUnstartable {
        app: app.name.clone(),
        process: process.clone(),
        reason: format!(
            "the name {text} that phase gives its container or volume is longer than the {MOST_DOCKER_NAME_BYTES} bytes that a Docker name may hold"
        ),
    })
}

/// Returns the Docker objects that starting `app` in `scope` creates: a
/// container for each process and the workspace's volumes that it mounts,
/// which outlive the run.
///
/// # Errors
///
/// Returns [`PhaseError::NotRunnable`] for a process that phase cannot run
/// in a container yet, and [`PhaseError::ProcessUnstartable`] for one
/// whose container name is too long.
pub(crate) fn objects(scope: &Scope, app: &AppPlan) -> Result<ContainerObjects, PhaseError> {
    let mut objects = ContainerObjects::default();
    // The containers are in dependency order, which the run record keeps,
    // so `down` stops them in reverse.
    let ordered = sorted(
        &app.processes,
        |process| &process.name,
        |process| &process.depends,
    );
    for process in ordered {
        runnable(app, process)?;
        let name = scope.container_name(&service(app, &process.name)?);
        objects.containers.push((
            process.name.clone(),
            docker_name(app, &process.name, name.as_str())?,
        ));
        for (volume, _) in mounted(app, process) {
            let name = docker_name(
                app,
                &process.name,
                scope.volume_name(&volume_key(volume)).as_str(),
            )?;
            if !objects.volumes.iter().any(|(known, _)| known == &name) {
                objects.volumes.push((name, VolumeLifetime::Workspace));
            }
        }
    }
    objects
        .volumes
        .sort_by(|(left, _), (right, _)| left.cmp(right));
    Ok(objects)
}

/// Returns the names of the variables of `process` whose values phase
/// digests: every variable of the process that the app's permissions do
/// not name as a secret, whatever the secrets' delivery.
fn digested(app: &AppPlan, process: &ProcessPlan) -> BTreeSet<String> {
    process
        .env
        .iter()
        .filter(|name| !app.is_secret(name))
        .cloned()
        .collect()
}

/// Returns the keyed digest of the values of the variables of `process`
/// that are not secrets in `environment`, under `key`, or `None` when the
/// environment cannot write a value, as one that predates
/// [`AppliedEnvironment::write_value`] cannot. A secret's value never
/// reaches the digest.
///
/// # Errors
///
/// Returns why the environment could not write a value, which names the
/// variable and holds no value.
pub(crate) fn values_digest(
    app: &AppPlan,
    process: &ProcessPlan,
    environment: &dyn AppliedEnvironment,
    key: &DigestKey,
) -> Result<Option<EnvDigest>, String> {
    match environment.digest_of(&digested(app, process), key) {
        Ok(digest) => Ok(Some(digest)),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// The text between a service and the digest of its values in the bytes
/// that [`plan_hash`] hashes.
const VALUES_SEPARATOR: &str = "\nphase/env-digest/v1:";

/// Returns the hash of the part of `app` that makes the container of
/// `process` in `scope`: its service in the compose file, which holds the
/// image, command, user, ports, mounts, labels, restart policy and stop,
/// and the names of its variables and secrets but no value, followed by
/// `values`, the keyed digest of the values of its variables that are not
/// secrets, when there is one. The hash covers the plan's command and not
/// the image's, which the compose file of a process with secret files also
/// holds. A container whose recorded hash differs runs another plan or
/// other values, and `up` replaces it.
///
/// # Errors
///
/// Returns the errors of [`compose_file()`].
pub(crate) fn plan_hash(
    scope: &Scope,
    app: &AppPlan,
    process: &ProcessName,
    values: Option<&EnvDigest>,
) -> Result<PlanHash, PhaseError> {
    let file = compose_file(scope, app, None)?;
    let service = service(app, process)?;
    let mut part = file
        .get("services")
        .and_then(|services| services.get(service.as_str()))
        .map(|service| keys_sorted(service).to_string())
        .unwrap_or_default();
    if let Some(values) = values {
        part.push_str(VALUES_SEPARATOR);
        for byte in values.bytes() {
            let _ = write!(part, "{byte:02x}");
        }
    }
    Ok(PlanHash::new(digest(part.as_bytes())))
}

/// Returns `value` with the keys of each object in sorted order, so its
/// text, and the plan hash of it, does not depend on whether serde_json
/// keeps keys in insertion order. A dependency of phase turns on that
/// order for every crate in the build, and the hash is the one of the
/// sorted text that phase wrote before.
pub(super) fn keys_sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.clone(), keys_sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(keys_sorted).collect()),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            other.clone()
        }
    }
}
