//! Creates and starts the containers of one app.
//!
//! [`app`] names the project's objects and writes its compose
//! file, which `docker compose up` reads from standard input, so the file
//! never reaches the disk. The `starting` module first checks that docker and
//! its compose plugin answer, pulls the app's image unless docker has it,
//! within the build deadline, creates the workspace's volumes that the app
//! mounts, and then launches the selected processes one at a time, in
//! dependency order. For each process the launch resolves the process's
//! environment, has the caller write the process's entry back to planned, removes a container
//! that holds the process's name and carries the app's labels,
//! checks that the process's published host ports are free, has the caller
//! record that Docker may create the container, and runs
//! `docker compose up` with the values of the process's variables on that
//! child alone, each under its private reference. When the app wants an
//! owner for a volume the process mounts, it creates the container with
//! `docker compose up --no-start` first, because Docker copies an image
//! directory's owner onto an empty volume at that moment, then gives each
//! such volume's root directory the app's owner through the volume-owner
//! step of [`volume_owner`](mod@crate::engine::container::volume_owner), and only then starts the container, so
//! the app's main process never runs with the wrong owner. A volume that
//! only processes `up` leaves running mount gets the same check, once, and
//! a check that cannot run becomes a note and leaves the container running.
//! The pull of the app's image and of the helper's image and the
//! resolution come before any removal, so a failure in either leaves the
//! old containers running. A process that receives secrets as files then
//! has each one written into its container's tmpfs through `docker exec`
//! with the value on standard input, as [`secrets`](crate::engine::container::secrets) says, and a
//! write that fails ends the start. The launch ends there, and the `ready`
//! module waits for the container before the next process starts. A pull
//! and a removal stop when the caller cancels. A `docker compose up` may end
//! by itself for a few seconds first, so that phase learns whether Docker made
//! the container.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::clock::now;
use crate::engine::container::ContainerError;
use crate::engine::container::app::{self, reference};
use crate::engine::container::command::Referenced;
use crate::engine::container::compose::{AppStep, AppUp, Ran, Up, app_up};
use crate::engine::container::names::{self, Scope, VolumeKey};
use crate::engine::container::objects::{Inspected, inspect_named};
use crate::engine::container::runner::clean_up::{discard_until, own_grace};
use crate::engine::container::runner::deliver_secrets::{
    Delivery, delivered, no_shell_hint, write_secrets,
};
use crate::engine::container::runner::ports::{port_named, taken_port, unpublished_port};
use crate::engine::container::runner::ready::Waiting;
use crate::engine::container::runner::starting::{ComposeStart, Prepared};
use crate::engine::container::runner::volumes::give_volume;
use crate::engine::container::runner::watch::{Watcher, read_state};
use crate::engine::container::runner::{Halt, docker_error, halt, left};
use crate::engine::containers::{Before, ContainerStart, ContainersStarted, StartedContainer};
use crate::error::PhaseError;
use crate::name::ProcessName;
use crate::plan::ProcessPlan;
use crate::record::ContainerId;
use crate::record::run::{PlanHash, VolumeOwner};
use crate::report::StartProblem;
use crate::source::Source;

/// Returns the record's id of the container that `inspected` names.
fn record_id(inspected: &Inspected) -> Result<ContainerId, PhaseError> {
    ContainerId::try_from(inspected.container.id().as_str().to_owned()).map_err(|_| {
        docker_error(&ContainerError::unexpected(
            "container inspect",
            Some(inspected.container.service().as_str()),
            "docker printed a container id that is not 64 hex digits",
        ))
    })
}

/// One process of a start on its way from no container to a started one.
struct Launch<'a> {
    /// The start it belongs to.
    start: &'a ContainerStart<'a>,
    /// The scope of its app.
    scope: &'a Scope,
    /// The empty project directory of the compose project.
    dir: &'a std::path::Path,
    /// The compose file for this process's environment.
    file: &'a serde_json::Value,
    /// The process's service.
    service: &'a names::ServiceName,
    /// The process's name.
    name: &'a ProcessName,
    /// The process.
    process: &'a ProcessPlan,
    /// The hash of the process's service in the plan.
    plan_hash: PlanHash,
    /// Whether the process receives secret files.
    secret_files: bool,
}

impl Launch<'_> {
    /// Runs `docker compose up` with `step` for the process, with the
    /// values of `env`, for at most `remaining`.
    fn compose(&self, env: Referenced<'_>, step: AppStep, remaining: Duration) -> Ran {
        let app = self.start.app;
        let runs_as_image_of = match &app.source {
            Source::Image { image } if app.container.user.is_none() => Some(image.as_str()),
            Source::Release { .. } | Source::Checkout { .. } | Source::Image { .. } => None,
        };
        app_up(
            &AppUp {
                scope: self.scope,
                dir: self.dir,
                file: self.file,
                service: self.service,
                step,
                runs_as_image_of,
            },
            env,
            (remaining, self.start.cancel),
        )
    }

    /// Has the caller record that Docker is about to be asked for the
    /// container. A cancel that came first leaves Docker unasked, and the
    /// record as it is.
    fn asking(
        &self,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
    ) -> Result<(), Halt> {
        if self.start.cancel.is_cancelled() {
            return Err(Halt::Cancelled);
        }
        Ok(before(Before::Create(self.name, &self.plan_hash))?)
    }

    /// Reports the container `inspected` of the process in `started`.
    fn report(
        &self,
        inspected: &Inspected,
        started: &mut ContainersStarted,
    ) -> Result<(), PhaseError> {
        started.containers.push(StartedContainer {
            process: self.name.clone(),
            id: record_id(inspected)?,
            plan_hash: self.plan_hash.clone(),
            ready: None,
        });
        Ok(())
    }

    /// Returns whether the start goes on after the `docker compose up`
    /// that ended as `ran`, after which Docker lists the container if
    /// `listed`. `started` records a container that Docker makes none of,
    /// and the verdict of a taken port and of a deadline, which end the start.
    /// Any other failure ends it as an error.
    fn settled(
        &self,
        ran: Ran,
        listed: bool,
        started: &mut ContainersStarted,
    ) -> Result<bool, Halt> {
        if ran.settled && !listed {
            started.not_made.push(self.name.clone());
        }
        // The command may have ended by itself after a cancel.
        if self.start.cancel.is_cancelled() {
            return Err(Halt::Cancelled);
        }
        match ran.up {
            Ok(Up::Started) => Ok(true),
            Ok(Up::PortAllocated {
                port: number,
                docker_line,
            }) => {
                let Some(port) = port_named(self.start.app, self.process, number) else {
                    return Err(unpublished_port(self.service, docker_line));
                };
                started.problem = Some((
                    self.name.clone(),
                    StartProblem::port_taken(port, Vec::new()),
                ));
                Ok(false)
            }
            Err(error @ ContainerError::Cancelled { .. }) => Err(halt(&error)),
            // The ready deadline stopped `compose up`, so phase does not
            // know whether the container would have started.
            Err(_) if now() >= self.start.deadline => {
                started.uncertain = Some(self.name.clone());
                Ok(false)
            }
            Err(error) => Err(halt(&no_shell_hint(error, self.secret_files))),
        }
    }

    /// Creates the process's container with the values of `env` and gives
    /// each of `owned`'s volumes to its owner, and returns whether the
    /// start goes on. Docker copies an image directory's owner onto an
    /// empty volume when it creates the container, so the owner is set
    /// after the creation and before the start. The created container is
    /// reported, so a failure that follows removes it.
    fn create_and_own(
        &self,
        env: Referenced<'_>,
        remaining: Duration,
        owned: (&VolumeOwner, &BTreeSet<VolumeKey>),
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Result<bool, Halt> {
        let created = self.compose(env, AppStep::Create, remaining);
        let inspected = inspect_named(self.scope, self.service).map_err(|error| halt(&error))?;
        if let Some(inspected) = &inspected {
            self.report(inspected, started)?;
        }
        if !self.settled(created, inspected.is_some(), started)? {
            return Ok(false);
        }
        if inspected.is_none() {
            started.problem = Some((self.name.clone(), StartProblem::exited(None, None)));
            return Ok(false);
        }
        let (owner, volumes) = owned;
        for key in volumes {
            give_volume(self.start, self.scope, key, owner, before, started)?;
        }
        Ok(true)
    }
}

impl<'a> ComposeStart<'a> {
    /// Replaces the container of `process` with a new one, as the module
    /// docs say, and returns the wait for it to be ready, with the
    /// container as Docker had it when it started, or `None` when `started`
    /// says why the start ends.
    pub(super) fn launch(
        &self,
        prepared: &Prepared,
        process: &'a ProcessPlan,
        before: &mut dyn FnMut(Before<'_>) -> Result<(), PhaseError>,
        started: &mut ContainersStarted,
    ) -> Result<Option<(Waiting<'a>, Inspected)>, Halt> {
        let start = &self.start;
        let scope = &self.scope;
        let app = start.app;
        let name = &process.name;
        let service = app::service(app, name)?;
        // The environment is resolved before the old container is
        // removed, so a resolver that fails leaves it running.
        let environment =
            crate::env::resolve_required(start.env, &app.name, process, start.deadline).map_err(
                |source| PhaseError::Environment {
                    app: app.name.clone(),
                    source,
                },
            )?;
        let plan_hash = self
            .runner
            .planned_hash(scope, app, process, environment.as_ref())?;
        // The owner and the values of the secret files are settled
        // before the old container is removed, so a refusal, or an
        // environment that cannot write a value, leaves it running.
        let (owner, values) = match delivered(
            app,
            process,
            prepared.image_config.as_ref(),
            environment.as_ref(),
        )? {
            Some((owner, values)) => (Some(owner), values),
            None => (None, Vec::new()),
        };
        // An optional variable that the environment lacks is left
        // out of this child's compose file, so the container does
        // not receive it.
        let file = app::for_environment(
            scope,
            app,
            prepared.image_config.as_ref(),
            name,
            &environment.names(),
        )?;
        before(Before::Container(name))?;
        if let Some(existing) = inspect_named(scope, &service).map_err(|error| halt(&error))? {
            let grace = own_grace(&existing.container).min(left(start.deadline));
            discard_until(&existing, grace, start.cancel)?;
        }
        if let Some(port) = taken_port(app, process) {
            started.problem = Some((name.clone(), StartProblem::port_taken(port, Vec::new())));
            return Ok(None);
        }
        let remaining = left(start.deadline);
        if remaining.is_zero() {
            started.uncertain = Some(name.clone());
            return Ok(None);
        }
        let refer = |variable: &str| reference(app, name, variable);
        let referenced = || Referenced {
            environment: environment.as_ref(),
            reference: &refer,
            cleared: &prepared.cleared,
        };
        let launch = Launch {
            start,
            scope,
            dir: &prepared.dir,
            file: &file,
            service: &service,
            name,
            process,
            plan_hash,
            secret_files: owner.is_some(),
        };
        launch.asking(before)?;
        let volumes: BTreeSet<VolumeKey> = if prepared.wanted_owner.is_some() {
            app::process_volume_keys(app, std::slice::from_ref(name))
        } else {
            BTreeSet::new()
        };
        if let Some(wanted) = prepared
            .wanted_owner
            .as_ref()
            .filter(|_| !volumes.is_empty())
            && !launch.create_and_own(
                referenced(),
                remaining,
                (wanted, &volumes),
                before,
                started,
            )?
        {
            return Ok(None);
        }
        let up = launch.compose(referenced(), AppStep::Start, left(start.deadline));
        // `compose up` may have created the container before it failed,
        // so the container is reported, and stopped, whatever it said.
        let inspected = inspect_named(scope, &service).map_err(|error| halt(&error))?;
        if volumes.is_empty()
            && let Some(inspected) = &inspected
        {
            launch.report(inspected, started)?;
        }
        if !launch.settled(up, inspected.is_some(), started)? {
            return Ok(None);
        }
        let Some(inspected) = inspected else {
            started.problem = Some((name.clone(), StartProblem::exited(None, None)));
            return Ok(None);
        };
        // The secrets are written before the readiness wait, and a
        // write that fails ends the start, which removes the container.
        if let Some(owner) = &owner {
            write_secrets(
                &inspected,
                Delivery {
                    values,
                    // A new container has no old file to remove.
                    removed: Vec::new(),
                    owner,
                    docker_environment: self.runner.docker_environment.as_ref(),
                    starting: true,
                },
                (start.deadline, start.cancel),
            )
            .map_err(|error| halt(&error))?;
        }
        let watched = inspected.container.clone();
        let watcher = Watcher::new(move || read_state(&watched));
        let waiting = Waiting::new(
            app,
            process,
            (inspected.container.id(), watcher),
            start.deadline,
            self.runner.start_grace,
        );
        Ok(Some((waiting, inspected)))
    }
}
