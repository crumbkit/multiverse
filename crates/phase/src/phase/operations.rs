//! What a host program calls on a workspace: `up`, `down`, `restart` and
//! `sweep`, and the reads of its status, its logs and its dependencies.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use crate::cancel::Cancel;
use crate::engine::container::DockerCli;
use crate::engine::run::Pending;
use crate::env::EnvironmentSource;
use crate::error::PhaseError;
use crate::logs::{LineSink, LogRequest};
use crate::name::{AppName, WorkspaceId};
use crate::phase::{Phase, UpDeadlines};
use crate::plan::Plan;
use crate::record::Swept;
use crate::record::process::System;
use crate::record::store::RunStore;
use crate::record::sweep::{self, Reach, Waits};
use crate::report::{AppReport, Report};
use crate::select::Selection;
use crate::status::Status;

impl Phase {
    /// Starts the selected apps of `plan`, and the apps they depend on, in
    /// dependency order, resolving each process's environment through `env`
    /// just before it starts. When `cancel` is set, `up` stops what it
    /// started and returns.
    ///
    /// `up` takes the workspace's lifecycle lock, waiting up to the lock
    /// wait, and writes every process and container it will start into the
    /// run record before it starts any. For each host process it checks
    /// that nothing holds the process's port, starts the process's keeper,
    /// and waits until the readiness probe passes, before
    /// `deadlines.ready` and the process's ready timeout. A process
    /// without a probe is watched for the start grace instead. A process
    /// that ends meanwhile fails to start.
    ///
    /// A process that the run record names as running and holds as ready is
    /// left alone. `up` waits in the same way for a running host process
    /// that no command has seen ready, such as one whose `up` was killed,
    /// and starts and stops nothing of it. When that process ends or misses
    /// its timeout, its app fails with
    /// [`StartedBy::EarlierOperation`](crate::StartedBy::EarlierOperation),
    /// and a process that still runs keeps running. When it ended, `up`
    /// releases the lock and waits until the process's keeper has recorded
    /// the end, so it can return up to 5 seconds after its deadlines.
    ///
    /// Each container app is one Docker Compose project, and `up` starts
    /// its processes one at a time through `docker compose up`, waits for
    /// each to be ready, and records each container by its id. A process
    /// receives its variables that are not secrets through private
    /// references on its own `docker compose up` child, and no value
    /// reaches the compose file, an argument or a label. After its
    /// container starts, `up` writes each of its secrets to a file in the
    /// container's `/run/secrets` tmpfs through `docker exec`, with the
    /// value on standard input, before it waits for the process to be
    /// ready. It refuses a process whose secret files would belong to root
    /// with [`PhaseError::SecretOwnerUnknown`]. A process whose plan sets
    /// [`SecretDelivery::Env`](crate::SecretDelivery::Env) receives its
    /// secrets through private references instead.
    ///
    /// When a process fails to start, `up` stops what it started of that
    /// app, starts no further app, and reports which apps started. An app
    /// whose program comes from a release or a build, and a container app
    /// whose process runs once or names a working directory, is reported
    /// as errored with [`PhaseError::NotRunnable`]'s code, since a later
    /// release does that work, and the apps that depend on it do not start.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when `select` names what the
    /// plan lacks, [`PhaseError::Busy`] when another operation holds the
    /// lock, the errors of reading and writing the run record, and
    /// [`PhaseError::Environment`] when a value cannot be resolved. `up`
    /// resolves each process's environment just before it starts the
    /// process, so it may already have started earlier apps, and it stops
    /// everything it started before it returns any error.
    pub fn up(
        &self,
        plan: &Plan,
        select: &Selection,
        env: &dyn EnvironmentSource,
        deadlines: UpDeadlines,
        cancel: &Cancel,
    ) -> Result<Report, PhaseError> {
        self.engine(&self.containers())
            .up(plan, select, env, deadlines, cancel)
    }

    /// Returns the host apps of `plan` that [`Phase::up`] would leave
    /// alone, because each of their processes runs as phase's own from the
    /// current part of the plan and with the current values of the variables
    /// that its plan names in
    /// [`ProcessPlan::compared`](crate::ProcessPlan::compared). phase asks
    /// `env` for those values through
    /// [`EnvironmentSource::resolve_compared`] alone, and `up` asks for no
    /// others of these apps, so a host program can skip reading their
    /// secrets. An app whose values phase fails to compare is left out, and
    /// `up` reports why. A process that ends between this call and `up`
    /// makes `up` start it, and resolve its environment then. It takes the
    /// lifecycle lock while it reads. It writes nothing but the key of the
    /// digests, when a run record holds a digest and the key file is
    /// missing.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Busy`] when another operation holds the lock,
    /// the errors of reading the run record, and
    /// [`PhaseError::ProcessTable`] when phase cannot read processes.
    pub fn left_alone(
        &self,
        plan: &Plan,
        env: &dyn EnvironmentSource,
    ) -> Result<BTreeSet<AppName>, PhaseError> {
        self.engine(&self.containers()).left_alone(plan, env)
    }

    /// Returns each of `apps` that an [`Phase::up`] of `plan` would start or
    /// restart, in the order in which `up` starts them, so a host program
    /// can say what will start, or start nothing when `up` would change
    /// nothing. It reads the run record and the process table, compares
    /// values as [`Phase::left_alone`] does, takes the lifecycle lock while
    /// it reads, and starts nothing. A
    /// container app is always named, because only Docker knows whether its
    /// containers run as planned.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when `apps` names an app that
    /// `plan` lacks, the errors of [`Phase::left_alone`], and the error of
    /// a comparison that failed, which [`Phase::up`] would report.
    pub fn pending(
        &self,
        plan: &Plan,
        apps: &[AppName],
        env: &dyn EnvironmentSource,
    ) -> Result<Vec<Pending>, PhaseError> {
        self.engine(&self.containers()).pending(plan, apps, env)
    }

    /// Resolves the environment of the selected processes of `plan` that
    /// run again through `env`, then stops each one and starts it with its
    /// new environment, before `deadline`. A selected app with no running
    /// process is reported as not running, and `restart` starts nothing it
    /// depends on. Its stops give up at `deadline`, and a stop that
    /// `deadline` cuts off reports the app's stop as uncertain. When
    /// `cancel` is set, `restart` stops what it started of the app it was
    /// restarting, leaves the apps it already restarted running, and
    /// reports the apps it had not reached as untouched.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Phase::up`]. When a value cannot be
    /// resolved, `restart` has stopped nothing.
    pub fn restart(
        &self,
        plan: &Plan,
        select: &Selection,
        env: &dyn EnvironmentSource,
        deadline: Instant,
        cancel: &Cancel,
    ) -> Result<Report, PhaseError> {
        self.engine(&self.containers())
            .restart(plan, select, env, deadline, cancel)
    }

    /// Stops the selected apps of the workspace whose stable id is
    /// `workspace`, before `deadline`: each app before the apps that it
    /// depends on, and apps that do not depend on each other at the same
    /// time. The run record holds the dependencies, so `down` needs no plan.
    ///
    /// `down` never signals a process that phase cannot prove is its own.
    /// Such a process, and one that survives `KILL`, keeps its entry in the
    /// run record, and the report notes it. The run record is removed once
    /// everything it names is stopped.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Busy`] when another operation holds the lock,
    /// the errors of reading and writing the run record, and
    /// [`PhaseError::ProcessTable`] when phase cannot read or signal
    /// processes.
    pub fn down(
        &self,
        workspace: &WorkspaceId,
        select: &Selection,
        deadline: Instant,
    ) -> Result<Report, PhaseError> {
        self.engine(&self.containers())
            .down(workspace, select, deadline)
    }

    /// Forgets that the oneshots of `app` completed in the workspace whose
    /// stable id is `workspace`, so the next [`Phase::up`] that selects the
    /// app runs them again, and reports whether the run record held a
    /// completion. A host program calls it when something that a oneshot made
    /// is gone and neither the plan nor a dependency changed. It stops and
    /// starts nothing. A oneshot that still runs keeps running, and its end
    /// records a completion.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Busy`] when another operation holds the lock,
    /// and the errors of reading and writing the run record.
    pub fn forget_completion(
        &self,
        workspace: &WorkspaceId,
        app: &AppName,
    ) -> Result<bool, PhaseError> {
        self.engine(&self.containers())
            .forget_completion(workspace, app)
    }

    /// Returns, for each app of the run record of the workspace whose
    /// stable id is `workspace`, the apps of `running` that depend on it,
    /// directly or through a chain of other apps, from the dependencies that
    /// the record holds. A host keeps an app running while such an app does.
    /// A record that holds no dependencies, such as one an older phase
    /// wrote, gives no app a dependant. It stops nothing and takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::RecordUnreadable`] or
    /// [`PhaseError::NewerRecord`] when the record cannot be used.
    pub fn needed_by(
        &self,
        workspace: &WorkspaceId,
        running: &BTreeSet<AppName>,
    ) -> Result<BTreeMap<AppName, Vec<AppName>>, PhaseError> {
        let Some(record) = RunStore::new(&self.state_dir).read(workspace)? else {
            return Ok(BTreeMap::new());
        };
        let depends: BTreeMap<&AppName, &[AppName]> = record
            .apps
            .iter()
            .map(|app| (&app.name, app.depends.as_slice()))
            .collect();
        let mut needed: BTreeMap<AppName, Vec<AppName>> = BTreeMap::new();
        for dependant in running {
            // Each app that `dependant` reaches through its dependencies
            // is needed by it.
            let mut seen: BTreeSet<&AppName> = BTreeSet::new();
            let mut next: Vec<&AppName> = depends
                .get(dependant)
                .map(|direct| direct.iter().collect())
                .unwrap_or_default();
            while let Some(app) = next.pop() {
                if app == dependant || !seen.insert(app) {
                    continue;
                }
                needed
                    .entry(app.clone())
                    .or_default()
                    .push(dependant.clone());
                if let Some(further) = depends.get(app) {
                    next.extend(further.iter());
                }
            }
        }
        Ok(needed)
    }

    /// Returns the status of the workspace whose stable id is `workspace`.
    /// With the workspace's `plan`, the rows follow the plan and carry the
    /// sources, runners and addresses that only the plan gives. Without
    /// one, as when no plan can be built, the rows are the record's live
    /// entries. Either way `status` checks each live process with the
    /// process table and each live container with Docker, and reports an
    /// entry that the plan lacks. It takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::RecordUnreadable`] or
    /// [`PhaseError::NewerRecord`] when the record cannot be used, and
    /// [`PhaseError::ProcessTable`] when phase cannot read processes.
    pub fn status(
        &self,
        workspace: &WorkspaceId,
        plan: Option<&Plan>,
    ) -> Result<Status, PhaseError> {
        let sources = crate::status::Sources {
            state_dir: &self.state_dir,
            processes: &System,
            docker: &DockerCli::new(),
            labels: &self.labels,
        };
        crate::status::status(&RunStore::new(&self.state_dir), workspace, plan, sources)
    }

    /// Passes the lines of the requested log of the workspace whose stable
    /// id is `workspace` to `sink`, from the log's start or only its last
    /// `request.lines` lines, and with `request.follow` each later line
    /// until the sink breaks or nothing can write to the log any more. It
    /// reads a host process's log in parts, so only the sink's
    /// [`LineSink::room`] limits the last lines, and gives the sink
    /// [`crate::LogNote::Shortened`] when they do not fit and
    /// [`crate::LogNote::Emptied`] when the log is emptied before they are
    /// all read. A container's log comes from
    /// `docker logs`, after phase inspects the container with its app's
    /// labels. A container that has not started, that phase stopped, that
    /// docker no longer has, or that the record names by a name or id phase
    /// cannot use passes no lines, even with `request.follow`, and gives
    /// the sink the [`crate::LogNote`] that says which. It takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when phase knows no log of the
    /// process, [`PhaseError::LogUnreadable`] when the log cannot be read,
    /// [`PhaseError::Docker`] when `docker logs` fails, and
    /// [`PhaseError::NotBuilt`] for `request.since`, which phase does not
    /// carry out yet.
    pub fn logs(
        &self,
        workspace: &WorkspaceId,
        request: &LogRequest,
        sink: &mut dyn LineSink,
    ) -> Result<(), PhaseError> {
        crate::logs::logs(
            &RunStore::new(&self.state_dir),
            &self.state_dir,
            &self.labels,
            workspace,
            request,
            sink,
            &System,
        )
    }

    /// Returns the end of what a host process wrote to its log in the start that
    /// failed, so a host program can show it. `failed` is the report of its app
    /// from the operation. The text may hold a secret that the process printed,
    /// which the host program masks.
    ///
    /// It reads at most [`MOST_TAIL_BYTES`](crate::MOST_TAIL_BYTES) bytes. When
    /// the process wrote more, it leaves out the line that this limit cuts, so
    /// one huge line gives an empty text. It returns `None` when the operation
    /// of the report did not start the process, for a container, for a report
    /// that was read from JSON, and when the log cannot be read. It follows no
    /// symbolic link and no second hard link in place of the log, and waits for
    /// no writer of a pipe. It takes no lock.
    #[must_use]
    pub fn log_of_failed_start(
        &self,
        workspace: &WorkspaceId,
        failed: &AppReport,
    ) -> Option<String> {
        crate::logs::log_of_failed_start(&self.state_dir, workspace, failed)
    }

    /// Stops what the run record of the workspace whose stable id is
    /// `workspace` names and phase no longer supervises, and removes the
    /// record once everything it names is stopped. A workspace with no
    /// record has nothing to sweep.
    ///
    /// `sweep` takes the workspace's lifecycle lock, waiting up to the lock
    /// wait. It stops a host process only when the process's pid and start
    /// time both match the record, and reports
    /// [`SweepOutcome::PidReused`] when another process has the pid. When
    /// phase may not read the process that has the pid, as inside a
    /// sandbox, it reports [`SweepOutcome::Unknown`] and leaves the process
    /// and its record entry alone. It sends `TERM` to the process's group
    /// when the process leads its group, and to the process alone
    /// otherwise, waits up to the kill wait, then sends `KILL` and waits
    /// again. It removes the record's containers, networks and run volumes,
    /// and leaves volumes that hold the workspace's data.
    ///
    /// With `dry_run`, `sweep` reads the record without the lock, reports
    /// what it would stop, and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Busy`] when another operation holds the lock
    /// for all of the lock wait, [`PhaseError::RecordUnreadable`] or
    /// [`PhaseError::NewerRecord`] when the record cannot be used,
    /// [`PhaseError::Docker`] when the record names a Docker object and
    /// Docker does not answer or refuses, [`PhaseError::ProcessTable`] when
    /// phase cannot read or signal processes, and [`PhaseError::StateUnwritable`] when the
    /// record cannot be written. A failed sweep keeps the record, with each
    /// object's state as far as the sweep got.
    ///
    /// [`SweepOutcome::PidReused`]: crate::SweepOutcome::PidReused
    /// [`SweepOutcome::Unknown`]: crate::SweepOutcome::Unknown
    pub fn sweep(&self, workspace: &WorkspaceId, dry_run: bool) -> Result<Swept, PhaseError> {
        let store = RunStore::new(&self.state_dir);
        let waits = Waits {
            lock: self.lock_wait,
            kill: self.kill_wait,
        };
        let reach = Reach {
            docker: &DockerCli::new(),
            processes: &System,
            host: &System,
            labels: &self.labels,
        };
        sweep::sweep(&store, workspace, dry_run, reach, waits)
    }
}
