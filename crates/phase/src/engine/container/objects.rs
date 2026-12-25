//! The containers and volumes that the engine acts on, and the handles
//! that prove it checked their labels.
//!
//! An [`OwnedContainer`] or [`OwnedVolume`] exists only after a call here
//! inspected the object and found that its `mxv.workspace-id`,
//! `mxv.run-record` and `mxv.container` or `mxv.volume` labels name the
//! scope and the object, and a container's `mxv.app` label names its app. That call is the only place that fails with
//! [`Error::Foreign`]. Stopping, removing, deleting and following
//! the log of an object take its handle, so nothing outside this module
//! acts on an object whose labels it did not check.
//!
//! This file inspects containers and images. `stop` stops and removes a
//! container, `volumes` does the same work for a volume, `logs` reads a
//! container's log, and `published_port` asks a port that docker publishes.

use std::time::Duration;

use crate::cancel::Cancel;
use crate::engine::container::ContainerError as Error;
use crate::engine::container::app::SECRET_FILES;
use crate::engine::container::command::{quick, run_until};
use crate::engine::container::names::{ContainerId, Label, Scope, ServiceName};
use crate::engine::container::secrets::{IMAGE_CONFIG_FORMAT, ImageConfig};
use crate::printable::in_quotes;

mod logs;
mod published_port;
mod stop;
#[cfg(test)]
mod tests;
mod volumes;

#[cfg(test)]
use logs::logs_with;
pub(crate) use logs::{DOCKER_ERROR_PREFIXES, logs};
pub(crate) use published_port::answers_within;
#[cfg(test)]
pub(super) use stop::{STOP_TIMEOUT_FORMAT, stop_timeout_of};
pub(crate) use stop::{no_restart, remove, rm_args, stop, stop_seconds, stop_timeout, stop_until};
#[cfg(test)]
pub(super) use volumes::mint_volume;
pub(crate) use volumes::{
    OwnedVolume, delete_volume, ensure_volume, inspect_volume, reinspect_volume,
};

/// Returns the Go template that prints the labels at `path`, which differs
/// between containers and other objects, as one line of JSON for
/// [`Scope::owns`]. JSON escapes every tab and newline in a label's value,
/// so no value can reach another field or line.
fn labels_format(path: &str) -> String {
    format!("{{{{json {path}}}}}")
}

/// What `docker container inspect` reports about a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerState {
    /// The container runs.
    Running,
    /// The container is paused: its processes are frozen and keep their
    /// resources.
    Paused,
    /// The container exited and Docker is restarting it under its restart
    /// policy.
    Restarting,
    /// docker created the container and has not started it.
    Created,
    /// The container has stopped, with the exit code that docker reports.
    Exited(i32),
    /// docker printed a status that phase does not know, such as
    /// `removing`, or an exit code that is not a number, so phase cannot
    /// tell whether the container runs.
    Unknown,
}

impl ContainerState {
    /// Returns the state that docker prints as `<status> <exit code>`. A
    /// `dead` container is one that docker failed to remove after it
    /// stopped, so it has exited.
    pub(crate) fn parse(printed: &str) -> Self {
        let mut fields = printed.split_whitespace();
        match (fields.next(), fields.next(), fields.next()) {
            (Some("running"), _, None) => Self::Running,
            (Some("paused"), _, None) => Self::Paused,
            (Some("restarting"), _, None) => Self::Restarting,
            (Some("created"), _, None) => Self::Created,
            (Some("exited" | "dead"), Some(code), None) => {
                code.parse().map_or(Self::Unknown, Self::Exited)
            }
            _ => Self::Unknown,
        }
    }

    /// Reports whether the container runs or is paused, so it takes a stop
    /// signal. A container that Docker is restarting does not: `docker
    /// stop` first waits out Docker's restart delay.
    #[must_use]
    pub const fn runs(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }

    /// Reports whether the container is up: it runs, is paused, or Docker
    /// is restarting it.
    #[must_use]
    pub const fn is_up(self) -> bool {
        matches!(self, Self::Running | Self::Paused | Self::Restarting)
    }
}

/// A container whose labels name its scope and service, as an inspection
/// found them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedContainer {
    /// The scope that the labels name.
    scope: Scope,
    /// The service that the labels name.
    service: ServiceName,
    /// The container's id.
    id: ContainerId,
}

impl OwnedContainer {
    /// Returns the service that the container's labels name.
    #[must_use]
    pub const fn service(&self) -> &ServiceName {
        &self.service
    }

    /// Returns the container's id.
    pub(crate) const fn id(&self) -> &ContainerId {
        &self.id
    }
}

/// What an inspection of an owned container reported.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Inspected {
    /// The container.
    pub(crate) container: OwnedContainer,
    /// Its state.
    pub state: ContainerState,
    /// How many times Docker has restarted it under its restart policy.
    pub(crate) restarts: u32,
    /// Whether it receives secret files: its labels carry the secrets
    /// label, so it mounts the tmpfs at `/run/secrets` and starts through
    /// phase's wrapper. A container without it has no tmpfs, so it cannot
    /// receive a secret file without being recreated.
    pub(crate) files: bool,
    /// The user that it runs as, in Docker's `USER[:GROUP]` form, which is
    /// empty for root: the app's run-as user, or else the user of its image
    /// when it was created. A later image under the same tag does not
    /// change it. An inspection whose user cannot be read fails with
    /// [`DockerCause::Unexpected`](crate::DockerCause::Unexpected).
    pub(crate) user: String,
    /// When it last started, as docker prints it, for `docker logs
    /// --since`.
    pub(crate) started: String,
}

/// Returns the Go template of `docker container inspect` that prints what
/// [`mint_container`] reads.
fn container_format() -> String {
    format!(
        "{}\n{{{{.Id}}}}\n{{{{.State.Status}}}} {{{{.State.ExitCode}}}}\n{{{{.State.StartedAt}}}}\n{{{{.RestartCount}}}}\n{{{{json .Config.User}}}}",
        labels_format(".Config.Labels")
    )
}

/// Returns the container of `service` in `scope` that `docker container
/// inspect` of `target` printed as `printed`, in the format of
/// [`container_format`].
///
/// # Errors
///
/// Returns [`Error::Foreign`] when the labels do not name `scope` and
/// `service`, and [`Error::Failed`] when docker printed no container id or
/// a user that is not a JSON string.
pub(super) fn mint_container(
    scope: &Scope,
    service: &ServiceName,
    target: &str,
    printed: &str,
) -> Result<Inspected, Error> {
    let mut lines = printed.lines();
    let labels = lines.next().unwrap_or_default();
    if !scope.owns(labels, Label::Container, service.as_str()) {
        return Err(Error::Foreign {
            kind: "container",
            name: target.to_owned(),
        });
    }
    let printed_id = lines.next().unwrap_or_default().trim();
    let id = ContainerId::new(printed_id).map_err(|_| {
        Error::unexpected(
            "container inspect",
            Some(service.as_str()),
            format!(
                "docker printed {printed_id} as the container's id",
                printed_id = in_quotes(&printed_id)
            ),
        )
    })?;
    let printed_state = lines.next().unwrap_or_default();
    let state = ContainerState::parse(printed_state);
    let started = lines.next().unwrap_or_default().trim().to_owned();
    let restarts = lines
        .next()
        .and_then(|line| line.trim().parse().ok())
        .unwrap_or_default();
    // An empty user means root, so a user that cannot be read is an error
    // and never counts as root.
    let printed_user = lines.next().unwrap_or_default().trim();
    let user = serde_json::from_str::<String>(printed_user).map_err(|_| {
        Error::unexpected(
            "container inspect",
            Some(service.as_str()),
            format!(
                "docker printed {printed_user} as the container's user",
                printed_user = in_quotes(&printed_user)
            ),
        )
    })?;
    Ok(Inspected {
        container: OwnedContainer {
            scope: scope.clone(),
            service: service.clone(),
            id,
        },
        state,
        restarts,
        files: has_secret_files(scope, labels),
        user,
        started,
    })
}

/// Reports whether `labels`, a container's labels printed as JSON, carry
/// `scope`'s label of a container that receives secret files.
fn has_secret_files(scope: &Scope, labels: &str) -> bool {
    let secrets = scope.identity().labels.key(Label::Secrets);
    serde_json::from_str::<Option<std::collections::BTreeMap<String, String>>>(labels)
        .ok()
        .flatten()
        .is_some_and(|labels| labels.get(&secrets).map(String::as_str) == Some(SECRET_FILES))
}

/// Inspects the container that `target`, its id or its name, names, and
/// returns it as the container of `service` in `scope`, or `None` when no
/// container has `target`.
fn inspect(scope: &Scope, service: &ServiceName, target: &str) -> Result<Option<Inspected>, Error> {
    let format = container_format();
    let finished = quick(
        ["container", "inspect", "--format", &format, "--", target],
        "container inspect",
    )?;
    if finished.missing() {
        return Ok(None);
    }
    let printed = finished.checked("container inspect", Some(service.as_str()))?;
    mint_container(scope, service, target, &printed).map(Some)
}

/// Inspects the container with the id `id`, which mxv recorded as the
/// container of `service` in `scope`, or returns `None` when docker no
/// longer has it.
///
/// # Errors
///
/// Returns [`Error::Foreign`] when the container's labels do not name
/// `scope` and `service`, and the errors of `docker version` and
/// [`Error::Failed`].
pub(crate) fn inspect_id(
    scope: &Scope,
    service: &ServiceName,
    id: &ContainerId,
) -> Result<Option<Inspected>, Error> {
    inspect(scope, service, id.as_str())
}

/// Inspects the container that has the name of `service` in `scope`, or
/// returns `None` when no container has the name.
///
/// # Errors
///
/// Returns the errors of [`inspect_id`].
pub(crate) fn inspect_named(
    scope: &Scope,
    service: &ServiceName,
) -> Result<Option<Inspected>, Error> {
    inspect(scope, service, scope.container_name(service).as_str())
}

/// Inspects `container` again, or returns `None` when docker no longer has
/// it.
///
/// # Errors
///
/// Returns [`Error::Foreign`] when the container's labels no longer name
/// its scope and service, the errors of checking that docker answers, and
/// [`Error::Failed`].
pub fn reinspect(container: &OwnedContainer) -> Result<Option<Inspected>, Error> {
    inspect_id(&container.scope, &container.service, &container.id)
}

/// Pulls `image` unless docker already has it, within `deadline`, and
/// stops the pull with [`Error::Cancelled`] once `cancel` is set.
///
/// # Errors
///
/// Returns the errors of `docker version` and [`Error::Failed`] when the
/// pull fails or misses its deadline.
pub(crate) fn ensure_image(
    image: &crate::source::ImageReference,
    deadline: Duration,
    cancel: &Cancel,
) -> Result<(), Error> {
    let image = image.as_str();
    let found = quick(
        ["image", "inspect", "--format", "{{.Id}}", "--", image],
        "image inspect",
    )?;
    if !found.missing() {
        found.checked("image inspect", None)?;
        return Ok(());
    }
    run_until(["pull", "--quiet", "--", image], "pull", deadline, cancel)
        .and_then(|pulled| pulled.checked("pull", None))
        .map_err(Error::in_pull)?;
    Ok(())
}

/// Returns the entrypoint, command and user of `image`, which docker has.
///
/// # Errors
///
/// Returns the errors of `docker version` and [`Error::Failed`] when
/// docker cannot inspect the image or prints something else.
pub(crate) fn image_config(image: &str) -> Result<ImageConfig, Error> {
    let printed = quick(
        [
            "image",
            "inspect",
            "--format",
            IMAGE_CONFIG_FORMAT,
            "--",
            image,
        ],
        "image inspect",
    )?
    .checked("image inspect", None)?;
    ImageConfig::parse(&printed).ok_or_else(|| {
        Error::unexpected(
            "image inspect",
            None,
            "docker printed an entrypoint, command and user that phase cannot read",
        )
    })
}
