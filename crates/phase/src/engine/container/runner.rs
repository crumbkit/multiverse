//! The container runner of `up`, `down` and `restart`, which runs each
//! container app of a plan as one compose project through the `docker`
//! program and its `compose` plugin.
//!
//! This file holds the runner and answers each call of the engine.
//! `starting` goes on with the start of an app, and `launch` creates and
//! starts each of its containers, with `volumes`, `ports`,
//! `deliver_secrets` and `ready` for their steps. `watch` and `logs` read a
//! container's state and output while it waits. `rewrite` writes secrets
//! again into a container that runs, and `clean_up` stops and removes
//! containers.
//!
//! `running` tells `up` which recorded containers still run as the plan
//! asks: Docker has the recorded id, the container's labels name the
//! workspace, app and process, Docker's status is exactly `running`, and
//! the recorded plan hash is the hash of the process's service in the
//! plan. A container with secret files that Docker has restarted does not
//! count, because the restart emptied its tmpfs. `up` leaves those alone
//! and asks `start` only for the others.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::clock::{deadline_in, now};
use crate::engine::container::names::{self, Identity, LabelPrefix, Scope};
use crate::engine::container::objects::{ContainerState, inspect_id};
use crate::engine::container::{ContainerError, app, volume_owner};
use crate::engine::containers::{
    ContainerObjects, ContainerRewrite, ContainerRunner, ContainerStart, ContainerStop,
    ContainerStopped, ContainersStart, Rewritten,
};
use crate::engine::wait_notice::Notices;
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::docker::DockerError;
use crate::record::run::{ContainerEntry, PlanHash};
use crate::record::store::RunStore;
use crate::source::ImageReference;

mod clean_up;
mod deliver_secrets;
mod launch;
mod logs;
mod ports;
mod ready;
mod rewrite;
mod starting;
#[cfg(test)]
mod tests;
mod volumes;
mod watch;

#[cfg(test)]
use crate::engine::container::objects::{self, Inspected, inspect_named};
#[cfg(test)]
use crate::engine::container::secrets::{self, SecretBytes};
#[cfg(test)]
use clean_up::settled;
use clean_up::{CREATION_LOOK, stop_one};
#[cfg(test)]
use deliver_secrets::{Delivery, delivered, ended_message, secret_values, write_secrets};
pub(crate) use logs::recorded_logs;
#[cfg(test)]
use logs::{CUT_LINE, DockerLogs, just_after};
#[cfg(test)]
use ready::{Attempts, look_at_grace};
#[cfg(test)]
use rewrite::lost_secrets;
use starting::ComposeStart;
#[cfg(test)]
use watch::{Seen, Watcher, seen};

/// The container runner that runs the `docker` program found on `PATH`.
#[derive(Clone, Debug)]
pub(crate) struct ComposeRunner {
    /// The directory of phase's state, which holds the run records whose
    /// paths label the containers, and the empty project directory of
    /// every compose project.
    state_dir: PathBuf,
    /// How long `start` watches a process without a readiness probe.
    start_grace: Duration,
    /// The only environment of the `docker exec` that writes a secret, or
    /// `None` for the host program's whole environment.
    docker_environment: Option<BTreeMap<String, String>>,
    /// The image that `start` makes sure Docker has before it runs a
    /// volume-owner helper, which only a test changes.
    helper_image: ImageReference,
    /// The prefix of the keys of the labels of the objects that the runner
    /// creates and finds.
    labels: LabelPrefix,
    /// What the runner tells of a long wait, or `None` for nothing.
    wait_notice: Option<Notices>,
    /// Set once docker's daemon has answered a start of this runner, so one
    /// command asks once however many apps it starts. A failure is not
    /// kept.
    docker_answered: OnceCell<()>,
    /// Set once docker has run its `compose` plugin, in the same way.
    compose_answered: OnceCell<()>,
}

impl ComposeRunner {
    /// Returns the runner of the phase whose state is in `state_dir` and
    /// which watches a process without a probe for `start_grace` and
    /// labels its objects under `labels`.
    pub(crate) fn new(state_dir: PathBuf, start_grace: Duration, labels: LabelPrefix) -> Self {
        Self {
            state_dir,
            start_grace,
            docker_environment: None,
            helper_image: ImageReference::of_volume_helper(),
            labels,
            wait_notice: None,
            docker_answered: OnceCell::new(),
            compose_answered: OnceCell::new(),
        }
    }

    /// Returns this runner with `image` as the helper image it pulls.
    #[cfg(test)]
    pub(crate) fn with_helper_image(mut self, image: ImageReference) -> Self {
        self.helper_image = image;
        self
    }

    /// Returns this runner with `vars` as the only environment of the
    /// `docker exec` that writes a secret, or with the host program's
    /// whole environment when `vars` is `None`.
    pub(crate) fn with_docker_environment(
        mut self,
        vars: Option<BTreeMap<String, String>>,
    ) -> Self {
        self.docker_environment = vars;
        self
    }

    /// Returns this runner with `notices` as what it tells of a long wait, or
    /// nothing when it is `None`.
    pub(crate) fn with_wait_notice(mut self, notices: Option<Notices>) -> Self {
        self.wait_notice = notices;
        self
    }

    /// Returns what this runner tells of a long wait, which the host apps of
    /// the same operation tell too.
    pub(crate) const fn wait_notice(&self) -> Option<&Notices> {
        self.wait_notice.as_ref()
    }

    /// Returns the scope of `app` in `workspace`.
    fn scope(&self, workspace: &WorkspaceId, app: &AppName) -> Scope {
        Scope::app(
            Identity {
                id: workspace.clone(),
                run_record: RunStore::new(&self.state_dir).path(workspace),
                labels: self.labels.clone(),
            },
            app,
        )
    }

    /// Returns the plan hash of the container of `process` of `app` in
    /// `scope` with the values of `environment`: [`app::plan_hash`] with
    /// the keyed digest of the values of its variables that are not
    /// secrets, under the key in phase's state directory.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::StateUnwritable`] when phase cannot create or
    /// use the key file, [`PhaseError::ProcessUnstartable`] when the
    /// environment cannot write a value, and the errors of
    /// [`app::plan_hash`].
    fn planned_hash(
        &self,
        scope: &Scope,
        app: &AppPlan,
        process: &ProcessPlan,
        environment: &dyn AppliedEnvironment,
    ) -> Result<PlanHash, PhaseError> {
        let key = crate::env::digest::load_key(&self.state_dir)?;
        let values = app::values_digest(app, process, environment, &key).map_err(|reason| {
            PhaseError::ProcessUnstartable {
                app: app.name.clone(),
                process: process.name.clone(),
                reason,
            }
        })?;
        app::plan_hash(scope, app, &process.name, values.as_ref())
    }

    /// Returns the project directory of every compose project, which holds
    /// no file, after creating it.
    fn project_dir(&self) -> Result<PathBuf, PhaseError> {
        let dir = self.state_dir.join("compose");
        std::fs::create_dir_all(&dir).map_err(|source| PhaseError::StateUnwritable {
            path: dir.clone(),
            source,
        })?;
        Ok(dir)
    }
}

/// Returns the failure of a container step as phase reports it: Docker
/// did not answer when its program is missing or its daemon does not
/// answer, and it refused otherwise. It keeps the step's cause. The
/// message holds no value of a variable, because no value is ever an
/// argument, a compose file entry or a label.
pub(crate) fn docker_error(error: &ContainerError) -> PhaseError {
    let source = match error {
        ContainerError::Missing { .. } | ContainerError::Unavailable { .. } => {
            DockerError::unavailable(error.to_string())
        }
        ContainerError::ComposeMissing { .. }
        | ContainerError::NoAddressPool { .. }
        | ContainerError::Failed { .. }
        | ContainerError::Cancelled { .. }
        | ContainerError::Foreign { .. }
        | ContainerError::Unreadable { .. } => DockerError::refused(error.to_string()),
    };
    PhaseError::Docker {
        source: error.describe(source.with_cause(error.cause())),
    }
}

/// What ended a start before every process was ready.
enum Halt {
    /// The caller cancelled the start.
    Cancelled,
    /// Docker, or a step around it, failed.
    Failed(PhaseError),
}

impl From<PhaseError> for Halt {
    fn from(error: PhaseError) -> Self {
        Self::Failed(error)
    }
}

/// Returns how a container step that failed with `error` ends the start.
fn halt(error: &ContainerError) -> Halt {
    match error {
        ContainerError::Cancelled { .. } => Halt::Cancelled,
        ContainerError::Missing { .. }
        | ContainerError::ComposeMissing { .. }
        | ContainerError::NoAddressPool { .. }
        | ContainerError::Unavailable { .. }
        | ContainerError::Failed { .. }
        | ContainerError::Foreign { .. }
        | ContainerError::Unreadable { .. } => Halt::Failed(docker_error(error)),
    }
}

/// Returns the time from now until `deadline`, or zero once it has passed.
fn left(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(now())
}

impl ContainerRunner for ComposeRunner {
    fn objects(
        &self,
        workspace: &WorkspaceId,
        app: &AppPlan,
    ) -> Result<ContainerObjects, PhaseError> {
        app::objects(&self.scope(workspace, &app.name), app)
    }

    fn start<'a>(&'a self, start: ContainerStart<'a>) -> Box<dyn ContainersStart + 'a> {
        Box::new(ComposeStart::new(self, start))
    }

    fn running(
        &self,
        workspace: &WorkspaceId,
        app: &AppPlan,
        containers: &[ContainerEntry],
    ) -> Result<Vec<ProcessName>, PhaseError> {
        let scope = self.scope(workspace, &app.name);
        let mut running = Vec::new();
        for entry in containers {
            let (Ok(service), Some(Ok(id))) = (
                names::ServiceName::new(entry.process.as_str()),
                entry
                    .id
                    .as_ref()
                    .map(|id| names::ContainerId::new(id.as_str())),
            ) else {
                continue;
            };
            // A container without a recorded plan hash is not one that
            // phase finished starting, so `start` replaces it. `rewrite`
            // compares the hash, because it needs the process's resolved
            // environment.
            if entry.plan_hash.is_none() {
                continue;
            }
            // Docker's restart of a container empties its tmpfs, so a
            // container that waits for its secrets' files after a restart
            // is not running as planned, and `start` replaces it.
            let files = app
                .processes
                .iter()
                .find(|process| process.name == entry.process)
                .is_some_and(|process| app::file_secrets(app, process).next().is_some());
            match inspect_id(&scope, &service, &id) {
                Ok(Some(inspected)) if files && inspected.restarts > 0 => {}
                Ok(Some(inspected)) if inspected.state == ContainerState::Running => {
                    running.push(entry.process.clone());
                }
                // A container that is gone, has stopped, is restarting, or
                // no longer carries the app's labels is not running as the
                // record says, so `start` replaces it.
                Ok(_) | Err(ContainerError::Foreign { .. }) => {}
                Err(error) => return Err(docker_error(&error)),
            }
        }
        Ok(running)
    }

    fn started_at(
        &self,
        workspace: &WorkspaceId,
        app: &AppName,
        containers: &[ContainerEntry],
    ) -> Result<Vec<(ProcessName, String)>, PhaseError> {
        let scope = self.scope(workspace, app);
        let mut started = Vec::new();
        for entry in containers {
            let (Ok(service), Some(Ok(id))) = (
                names::ServiceName::new(entry.process.as_str()),
                entry
                    .id
                    .as_ref()
                    .map(|id| names::ContainerId::new(id.as_str())),
            ) else {
                continue;
            };
            match inspect_id(&scope, &service, &id) {
                Ok(Some(inspected)) => started.push((entry.process.clone(), inspected.started)),
                Ok(None) | Err(ContainerError::Foreign { .. }) => {}
                Err(error) => return Err(docker_error(&error)),
            }
        }
        Ok(started)
    }

    fn rewrite(&self, rewrite: &ContainerRewrite<'_>) -> Result<Rewritten, PhaseError> {
        self.rewrite_files(rewrite)
    }

    fn stop(
        &self,
        stop: &ContainerStop<'_>,
    ) -> Vec<(ProcessName, Result<ContainerStopped, PhaseError>)> {
        let scope = self.scope(stop.workspace, stop.app);
        let mut look: Option<Instant> = None;
        let stopped = stop
            .containers
            .iter()
            .rev()
            .map(|entry| {
                let creating = stop.creating.contains(&entry.process).then(|| {
                    *look.get_or_insert_with(|| deadline_in(CREATION_LOOK).min(stop.deadline))
                });
                (
                    entry.process.clone(),
                    stop_one(&scope, entry, creating, stop.deadline),
                )
            })
            .collect();
        // A volume-owner helper that an interrupted `up` left behind is
        // removed too, so it does not keep a volume in use. The run record
        // does not name it, so a failure here is no container's result,
        // and the next `up` or sweep removes the helper.
        let _ = volume_owner::remove_helpers(scope.identity(), Some(stop.app));
        stopped
    }
}
