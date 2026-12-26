//! The Docker of phase's `sweep`, which runs the `docker` program.
//!
//! It matches an object by phase's workspace label, such as
//! `mxv.workspace-id` under the prefix `mxv.`, and its run-record label,
//! `<prefix>run-record`, which must name the run
//! record of this state directory. An object without either label never
//! matches, even by a recorded id, so `sweep` never removes it. Labels are read as JSON and compared exactly.
//!
//! An object is gone only when Docker's daemon answered that it does not
//! have it. Every other failure, such as an unknown context, a daemon that
//! does not answer or a missing `docker` program, fails the call with
//! [`DockerFailure::Unavailable`](crate::DockerFailure::Unavailable).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::time::Duration;

use crate::DockerCause;
use crate::engine::container::app::SECRET_FILES;
use crate::engine::container::command::{
    DOCKER, DOCKER_DEADLINE, Finished, check_with, message, quick_with, run_program,
};
use crate::engine::container::compose::ComposeEnv;
use crate::engine::container::names::{Identity, Label};
use crate::engine::container::objects::{rm_args, stop_seconds};
use crate::engine::container::volume_owner;
use crate::engine::container::{ContainerError, ContainerState};
use crate::record::docker::{
    Docker, DockerError, DockerId, DockerKind, DockerObject, SeenContainer,
};

#[cfg(test)]
mod tests;

/// The Docker that runs the `docker` program for phase's `sweep`.
#[derive(Clone, Debug)]
pub(crate) struct DockerCli {
    /// The `docker` program.
    program: OsString,
}

impl DockerCli {
    /// Returns the Docker that runs the `docker` program found on `PATH`.
    pub(crate) fn new() -> Self {
        Self::with_program(DOCKER.into())
    }

    /// Returns the Docker that runs `program` as the `docker` program.
    pub(crate) const fn with_program(program: OsString) -> Self {
        Self { program }
    }

    /// Returns the `docker` program.
    fn program(&self) -> &OsStr {
        &self.program
    }

    /// Reports whether an object with `labels` belongs to the workspace
    /// `identity` names, as [`Identity::names`] says.
    fn ours(identity: &Identity, labels: &BTreeMap<String, String>) -> bool {
        identity.names(labels)
    }

    /// Inspects `object` with the Go template `format`, whose first line is
    /// the object's id and whose second is its labels as [`fn@format`]
    /// prints them, and returns the id and the lines after the labels, or
    /// `None` when the daemon answered that the object does not exist or
    /// it does not carry this workspace's labels.
    fn inspect(
        &self,
        object: &DockerObject<'_>,
        format: &str,
    ) -> Result<Option<(String, String)>, DockerError> {
        let (noun, _, _) = inspect_of(object.kind);
        let operation = inspect_operation(object.kind);
        let target = object
            .id
            .map_or_else(|| object.name.as_str(), DockerId::as_str);
        let finished = quick_with(
            self.program(),
            [noun, "inspect", "--format", format, "--", target],
            operation,
        )
        .map_err(|error| unavailable(&error))?;
        if finished.missing() {
            return Ok(None);
        }
        if !finished.status.success() {
            let id = object
                .id
                .filter(|_| object.kind == DockerKind::Container)
                .map(DockerId::as_str);
            return Err(
                DockerError::unavailable(message(&finished.stderr)).during_on_id(operation, id)
            );
        }
        let mut lines = finished.stdout.lines();
        let id = lines.next().unwrap_or_default();
        let labels = labels(lines.next().unwrap_or_default()).unwrap_or_default();
        if id.is_empty() || !Self::ours(object.identity, &labels) {
            return Ok(None);
        }
        let rest: Vec<&str> = lines.collect();
        Ok(Some((id.to_owned(), rest.join("\n"))))
    }

    /// Returns the failure of the call `operation` on the container whose
    /// id is `id` that failed with `finished`: Docker did not answer when
    /// its daemon does not answer now, and otherwise it refused.
    fn failure(
        &self,
        finished: &Finished,
        operation: &'static str,
        id: Option<&str>,
    ) -> DockerError {
        match check_with(self.program()) {
            Ok(()) => DockerError::refused(message(&finished.stderr)).during_on_id(operation, id),
            Err(error) => unavailable(&error),
        }
    }
}

impl DockerCli {
    /// Removes the container `id` as `down` removes one. It turns off the
    /// container's restart policy and reads its status again. A running or
    /// paused container gets its stop signal and waits up to `wait`; any
    /// other container, such as one that Docker is restarting, is removed
    /// at once, because `docker stop` would first wait out Docker's restart
    /// delay. Docker refuses to update a container that has stopped, so a
    /// refused update fails the removal only when the container still runs.
    /// docker removes the container's anonymous volumes with it, and its
    /// named volumes stay.
    fn remove_container(&self, id: &str, wait: Duration) -> Result<(), DockerError> {
        let updated = quick_with(
            self.program(),
            ["update", "--restart", "no", "--", id],
            "update",
        )
        .map_err(|error| unavailable(&error))?;
        let inspected = quick_with(
            self.program(),
            ["container", "inspect", "--format", STATE_FORMAT, "--", id],
            "container inspect",
        )
        .map_err(|error| unavailable(&error))?;
        if inspected.missing() {
            return Ok(());
        }
        if !inspected.status.success() {
            return Err(self.failure(&inspected, "container inspect", Some(id)));
        }
        let state = ContainerState::parse(&inspected.stdout);
        if state.runs() {
            if !updated.status.success() && !updated.missing() {
                return Err(self.failure(&updated, "update", Some(id)));
            }
            let seconds = stop_seconds(wait).to_string();
            let stopped = run_program(
                self.program(),
                ["stop", "--time", &seconds, "--", id],
                ComposeEnv,
                "stop",
                wait + DOCKER_DEADLINE,
            )
            .map_err(|error| unavailable(&error))?;
            if !stopped.status.success() && !stopped.missing() {
                return Err(self.failure(&stopped, "stop", Some(id)));
            }
        }
        let removed =
            quick_with(self.program(), rm_args(id), "rm").map_err(|error| unavailable(&error))?;
        if removed.status.success() || removed.missing() {
            Ok(())
        } else {
            Err(self.failure(&removed, "rm", Some(id)))
        }
    }
}

/// The Go template of `docker container inspect` that prints a container's
/// status and exit code, which [`ContainerState::parse`] reads.
const STATE_FORMAT: &str = "{{.State.Status}} {{.State.ExitCode}}";

/// Returns the Go template of `docker container inspect` that prints,
/// after [`STATE_FORMAT`], how many times Docker restarted a container and
/// the value of its secrets label, and on the next line when Docker last
/// started it, which [`status_state`] reads.
fn restarts_format(identity: &Identity) -> String {
    let secrets = identity.labels.key(Label::Secrets);
    format!(
        "{{{{.RestartCount}}}} {{{{index .Config.Labels {secrets:?}}}}}\n{{{{.State.StartedAt}}}}"
    )
}

/// Returns the state, the restarts and the start time of a container that
/// `docker container inspect` printed as `printed` with [`STATE_FORMAT`]
/// and [`restarts_format`]. A running container whose process receives
/// secret files and that Docker has restarted waits for files that its
/// restart removed, so it counts as restarting, as `up` counts it as not
/// running. A count that cannot be read and a time that docker did not
/// print are `None`.
fn status_state(printed: &str) -> SeenContainer {
    let mut lines = printed.lines();
    let state = ContainerState::parse(lines.next().unwrap_or_default());
    let mut fields = lines.next().unwrap_or_default().split_whitespace();
    let restarts = fields.next().and_then(|count| count.parse::<u32>().ok());
    let files = fields.next() == Some(SECRET_FILES);
    let started_at = lines
        .next()
        .map(str::trim)
        .filter(|stamp| !stamp.is_empty())
        .map(str::to_owned);
    let state =
        if state == ContainerState::Running && restarts.is_some_and(|count| count > 0) && files {
            ContainerState::Restarting
        } else {
            state
        };
    SeenContainer::new(state, restarts, started_at)
}

/// Returns the failure of a Docker that `error` shows does not answer,
/// with the cause of `error`.
fn unavailable(error: &ContainerError) -> DockerError {
    error.describe(DockerError::unavailable(error.to_string()).with_cause(error.cause()))
}

/// Returns the failure of the removal of the volume-owner helpers that
/// `error` ended. A Docker that did not answer in time counts as one that
/// does not answer, which a sweep treats as having no helpers to remove.
fn helper_removal_failure(error: &ContainerError) -> DockerError {
    match error.cause() {
        DockerCause::DockerMissing | DockerCause::DaemonUnavailable | DockerCause::TimedOut => {
            unavailable(error)
        }
        DockerCause::ComposeMissing
        | DockerCause::NoAddressPool
        | DockerCause::PullFailed
        | DockerCause::Refused
        | DockerCause::Cancelled
        | DockerCause::Foreign
        | DockerCause::Unexpected
        | DockerCause::Unknown => {
            error.describe(DockerError::refused(error.to_string()).with_cause(error.cause()))
        }
    }
}

/// Returns the operation of the inspect command of `kind`, as phase names
/// it in an error, such as `container inspect`.
const fn inspect_operation(kind: DockerKind) -> &'static str {
    match kind {
        DockerKind::Container => "container inspect",
        DockerKind::Network => "network inspect",
        DockerKind::Volume => "volume inspect",
        // [`unknown_kind`] refuses this kind before any inspect.
        DockerKind::Unknown => "inspect",
    }
}

/// Returns the words of the inspect command of `kind`, and the Go template
/// path of its id and labels.
const fn inspect_of(kind: DockerKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        DockerKind::Container => ("container", "{{.Id}}", ".Config.Labels"),
        DockerKind::Network => ("network", "{{.Id}}", ".Labels"),
        DockerKind::Volume => ("volume", "{{.Name}}", ".Labels"),
        // [`unknown_kind`] refuses this kind before any inspect.
        DockerKind::Unknown => ("object", "{{.Id}}", ".Labels"),
    }
}

/// Returns the Go template that prints an object's id on one line and its
/// labels on the next, as JSON. JSON escapes every tab and newline in a
/// label's value, so no value can reach another field or line.
fn format(kind: DockerKind) -> String {
    let (_, id, labels) = inspect_of(kind);
    format!("{id}\n{{{{json {labels}}}}}")
}

/// Refuses [`DockerKind::Unknown`], which only JSON from a newer phase
/// holds, so phase never runs a docker command on an object whose kind it
/// does not know.
fn unknown_kind(kind: DockerKind) -> Result<(), DockerError> {
    if kind == DockerKind::Unknown {
        return Err(
            DockerError::refused("phase does not know the kind of the object".to_owned())
                .with_cause(crate::record::DockerCause::Unexpected),
        );
    }
    Ok(())
}

/// Returns the labels that `docker inspect` printed as `printed`, the JSON
/// of [`fn@format`]'s second line, or `None` when they are not a map of
/// strings. Docker prints `null` for an object without labels.
fn labels(printed: &str) -> Option<BTreeMap<String, String>> {
    serde_json::from_str::<Option<BTreeMap<String, String>>>(printed)
        .ok()
        .flatten()
}

impl Docker for DockerCli {
    fn find(&self, object: &DockerObject<'_>) -> Result<Option<DockerId>, DockerError> {
        unknown_kind(object.kind)?;
        Ok(self
            .inspect(object, &format(object.kind))?
            .map(|(id, _)| DockerId::printed(object.kind, &id)))
    }

    fn name_taken(&self, object: &DockerObject<'_>) -> Result<bool, DockerError> {
        let operation = inspect_operation(DockerKind::Container);
        let name = object.name.as_str();
        let finished = quick_with(
            self.program(),
            ["container", "inspect", "--format", "{{.Id}}", "--", name],
            operation,
        )
        .map_err(|error| unavailable(&error))?;
        if finished.missing() {
            return Ok(false);
        }
        if finished.status.success() {
            return Ok(true);
        }
        Err(DockerError::unavailable(message(&finished.stderr)).during_on_id(operation, None))
    }

    fn container_seen(
        &self,
        object: &DockerObject<'_>,
    ) -> Result<Option<SeenContainer>, DockerError> {
        let format = format!(
            "{}\n{STATE_FORMAT}\n{}",
            format(DockerKind::Container),
            restarts_format(object.identity)
        );
        let object = DockerObject {
            kind: DockerKind::Container,
            ..*object
        };
        Ok(self
            .inspect(&object, &format)?
            .map(|(_, rest)| status_state(&rest)))
    }

    fn remove(&self, id: &DockerId, wait: Duration) -> Result<(), DockerError> {
        let (kind, id) = (id.kind(), id.as_str());
        unknown_kind(kind)?;
        let removed = match kind {
            DockerKind::Container | DockerKind::Unknown => return self.remove_container(id, wait),
            DockerKind::Network => {
                quick_with(self.program(), ["network", "rm", "--", id], "network rm")
            }
            DockerKind::Volume => {
                quick_with(self.program(), ["volume", "rm", "--", id], "volume rm")
            }
        }
        .map_err(|error| unavailable(&error))?;
        if removed.status.success() || removed.missing() {
            Ok(())
        } else {
            let operation = match kind {
                DockerKind::Network => "network rm",
                DockerKind::Container | DockerKind::Volume | DockerKind::Unknown => "volume rm",
            };
            Err(self.failure(&removed, operation, None))
        }
    }

    fn remove_volume_helpers(&self, identity: &Identity) -> Result<(), DockerError> {
        volume_owner::remove_helpers_with(self.program(), identity, None)
            .map_err(|error| helper_removal_failure(&error))
    }
}
