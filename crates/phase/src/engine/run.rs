//! `up`, `down` and `restart`: the engine's operations on a workspace, and
//! the state that one operation holds.
//!
//! Each operation takes the workspace's lifecycle lock through the run
//! record's [`Journal`], and holds it until it returns. `up` writes every
//! object that it will create into the record before it starts anything,
//! then starts apps in dependency order. For each host process it checks
//! the process's port, resolves the process's environment, starts its
//! keeper through the [`HostRunner`], records the keeper and the process
//! from the handshake, and waits for the process to be ready. A process
//! without a readiness probe is watched for the start grace instead, and a
//! process that ends meanwhile fails to start. `up` waits for a oneshot to
//! exit instead, and may leave one that has completed alone, as the
//! `oneshot` module says. Container apps go through the
//! [`ContainerRunner`].
//!
//! The `up`, `start_process` and `drift` modules say what `up` does when a
//! process fails to start, before each launch, and when the plan changed. The
//! `restart` module says how `restart` stops and starts an app.
//!
//! `down` and `restart` stop processes through [`HostRunner::stop`], which
//! never signals a process that phase cannot prove is its own, and the
//! record keeps such a process.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cancel::Cancel;
use crate::clock::{deadline_in, now};
use crate::engine::containers::ContainerRunner;
use crate::engine::host::HostRunner;
use crate::engine::keeper::KeeperCommand;
use crate::env::{AppliedEnvironment, EnvironmentSource};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::phase::UpDeadlines;
use crate::plan::restart::DEFAULT_STOP_GRACE;
use crate::plan::{Plan, ProcessKind, RunnerKind};
use crate::record::run::PlanHash;
use crate::record::store::{Journal, RunStore};
use crate::report::{Note, Report};
use crate::sandbox::WorkspacePaths;
use crate::select::Selection;

mod drift;
mod launch;
mod oneshot;
pub(crate) mod order;
mod ports;
mod process_sandbox;
mod ready;
mod restart;
mod start_containers;
mod start_process;
mod stop;
#[cfg(test)]
mod tests;
mod up;
mod watch;

pub(crate) use launch::process_dir;
pub(crate) use process_sandbox::{SandboxScope, app_ports, process_sandbox};

use drift::Recorded;
use order::choose;
use stop::{Stopped, Target};

/// What the engine's operations are given besides their arguments.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings<'a> {
    /// The directory of phase's state, which holds run records and logs.
    pub(crate) state_dir: &'a Path,
    /// How long an operation waits for the lifecycle lock.
    pub(crate) lock_wait: Duration,
    /// How long `up` watches a process without a readiness probe.
    pub(crate) start_grace: Duration,
    /// How long phase waits after `KILL`.
    pub(crate) kill_wait: Duration,
    /// The program that runs keepers, or `None` when the host gave none.
    pub(crate) keeper: Option<&'a KeeperCommand>,
    /// The variables that keepers and apps inherit, `PATH` and `HOME`.
    pub(crate) inherited: &'a BTreeMap<String, String>,
    /// The paths that the host program protects from sandboxed apps, such
    /// as its own state and data directories.
    pub(crate) protected: &'a [PathBuf],
}

/// The engine of one operation: its settings and what it reaches the
/// machine through.
pub(crate) struct Engine<'a> {
    /// The settings.
    pub(crate) settings: Settings<'a>,
    /// The runner of host processes.
    pub(crate) host: &'a dyn HostRunner,
    /// The runner of container apps.
    pub(crate) containers: &'a dyn ContainerRunner,
}

impl Engine<'_> {
    /// Starts the selected apps of `plan` and what they depend on, as the
    /// module docs say.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when `select` names what the
    /// plan lacks, the errors of taking the lock and of reading and
    /// writing the record, and [`PhaseError::Environment`] after stopping
    /// what this `up` started when an environment cannot be resolved.
    pub(crate) fn up(
        &self,
        plan: &Plan,
        select: &Selection,
        env: &dyn EnvironmentSource,
        deadlines: UpDeadlines,
        cancel: &Cancel,
    ) -> Result<Report, PhaseError> {
        let chosen = choose(plan, select, true)?;
        let store = RunStore::new(self.settings.state_dir);
        let journal = Journal::open(&store, plan.id(), self.settings.lock_wait)?;
        let mut op = Op {
            engine: self,
            workspace: plan.id().clone(),
            plan_hash: PlanHash::new(plan.digest()),
            journal,
            env,
            deadlines,
            cancel,
            started: Vec::new(),
            ports: app_ports(plan),
            workspace_paths: plan.workspace_paths().clone(),
        };
        op.up(plan, &chosen)
    }

    /// Resolves the environment of each selected process that runs again,
    /// then stops and starts it, as the module docs say. A selected app
    /// with no running process is reported as not running, and `restart`
    /// starts nothing that it depends on.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Engine::up`]. When an environment cannot be
    /// resolved, `restart` has stopped nothing.
    pub(crate) fn restart(
        &self,
        plan: &Plan,
        select: &Selection,
        env: &dyn EnvironmentSource,
        deadline: Instant,
        cancel: &Cancel,
    ) -> Result<Report, PhaseError> {
        let chosen = choose(plan, select, false)?;
        let store = RunStore::new(self.settings.state_dir);
        let journal = Journal::open(&store, plan.id(), self.settings.lock_wait)?;
        let mut op = Op {
            engine: self,
            workspace: plan.id().clone(),
            plan_hash: PlanHash::new(plan.digest()),
            journal,
            env,
            deadlines: UpDeadlines::new(deadline, deadline),
            cancel,
            started: Vec::new(),
            ports: app_ports(plan),
            workspace_paths: plan.workspace_paths().clone(),
        };
        op.restart(&chosen)
    }

    /// Returns the host apps of `plan` that `up` would leave alone: every
    /// process of the app is a long-running one that phase's record names
    /// as running and as its own, and the entry records the hash of the
    /// process's current part of the plan. `up` resolves no environment for
    /// such an app, so a caller can skip reading its values. A oneshot, a
    /// process left stopping, and one whose group phase cannot vouch for
    /// leave their app out. It takes the lifecycle lock while it reads the
    /// record and writes nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of taking the lock, of reading the record and of
    /// reading the process table.
    pub(crate) fn left_alone(&self, plan: &Plan) -> Result<BTreeSet<AppName>, PhaseError> {
        let store = RunStore::new(self.settings.state_dir);
        let journal = Journal::open(&store, plan.id(), self.settings.lock_wait)?;
        let cancel = Cancel::new();
        let at = now();
        let op = Op {
            engine: self,
            workspace: plan.id().clone(),
            plan_hash: PlanHash::new(plan.digest()),
            journal,
            env: &Unresolved,
            deadlines: UpDeadlines::new(at, at),
            cancel: &cancel,
            started: Vec::new(),
            ports: app_ports(plan),
            workspace_paths: plan.workspace_paths().clone(),
        };
        let mut left = BTreeSet::new();
        for app in plan.apps() {
            if app.runner != RunnerKind::Host || app.processes.is_empty() {
                continue;
            }
            let mut alone = true;
            for process in &app.processes {
                alone = !matches!(process.kind, ProcessKind::Oneshot { .. })
                    && matches!(op.recorded(app, process)?, Recorded::Ours)
                    && op.drift(app, process).is_none();
                if !alone {
                    break;
                }
            }
            if alone {
                left.insert(app.name.clone());
            }
        }
        Ok(left)
    }

    /// Stops the selected apps of `workspace` in reverse dependency order,
    /// as the `stop` module says.
    ///
    /// # Errors
    ///
    /// Returns the errors of taking the lock and of reading and writing the
    /// record.
    pub(crate) fn down(
        &self,
        workspace: &WorkspaceId,
        select: &Selection,
        deadline: Instant,
    ) -> Result<Report, PhaseError> {
        stop::down(self, workspace, select, deadline)
    }

    /// Returns the log file of `process` of `app` in `workspace`.
    fn log_path(&self, workspace: &WorkspaceId, app: &AppName, process: &ProcessName) -> PathBuf {
        crate::logs::log_path(self.settings.state_dir, workspace, app, process)
    }
}

/// One `up` or `restart` in progress, which holds the lifecycle lock.
struct Op<'e, 's> {
    /// The engine.
    engine: &'e Engine<'e>,
    /// The workspace.
    workspace: WorkspaceId,
    /// The hash of the plan that this operation starts processes from.
    plan_hash: PlanHash,
    /// The record's journal, which holds the lock.
    journal: Journal<'s>,
    /// The source of each process's environment.
    env: &'e dyn EnvironmentSource,
    /// The deadlines.
    deadlines: UpDeadlines,
    /// The caller's flag.
    cancel: &'e Cancel,
    /// What this operation started, in order.
    started: Vec<Begun>,
    /// The loopback ports of each app of the plan, which a sandboxed app
    /// may connect to when it depends on that app.
    ports: BTreeMap<AppName, BTreeSet<u16>>,
    /// The workspace's own directory and protected paths, which the
    /// sandbox of each app keeps it out of.
    workspace_paths: WorkspacePaths,
}

/// Something that an operation started, which it stops again when the
/// caller cancels or a failure ends the operation. A process or container
/// that replaced a running one leaves this list once it is ready, so a
/// later failure leaves it running.
enum Begun {
    /// A host process and its keeper.
    Host(Target),
    /// The containers of an app.
    Containers(AppName),
}

impl Begun {
    /// Returns the app that the started object belongs to.
    const fn app(&self) -> &AppName {
        match self {
            Self::Host(target) => &target.app,
            Self::Containers(app) => app,
        }
    }
}

/// The stops of one cancelled or failed operation, by app: the notes they
/// added, and whether each stop left nothing behind.
type StopsByApp = BTreeMap<AppName, (Vec<Note>, bool)>;

impl Op<'_, '_> {
    /// Stops what this operation started from position `mark` on, in
    /// reverse order, adds the notes of each app's stops to `by_app` and
    /// to `notes`, and reports whether every stop left nothing behind. It
    /// goes on stopping after a failure, and returns the first failure
    /// once it has tried every stop.
    fn stop_since(
        &mut self,
        mark: usize,
        by_app: &mut StopsByApp,
        notes: &mut Vec<Note>,
    ) -> Result<bool, PhaseError> {
        let begun: Vec<Begun> = self.started.drain(mark..).rev().collect();
        let mut all = true;
        let mut first_error = None;
        for begun in begun {
            let (app_notes, app_all) = by_app
                .entry(begun.app().clone())
                .or_insert_with(|| (Vec::new(), true));
            let mut found = Vec::new();
            let stopped = self.stop_begun(&begun, &mut found);
            notes.extend(found.iter().cloned());
            app_notes.extend(found);
            match stopped {
                Ok(stopped) => {
                    *app_all &= stopped;
                    all &= stopped;
                }
                Err(error) => {
                    *app_all = false;
                    all = false;
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(all),
        }
    }

    /// Stops `begun` with a deadline that gives it its grace and twice the
    /// kill wait from now, and reports whether nothing of it is left.
    fn stop_begun(&mut self, begun: &Begun, notes: &mut Vec<Note>) -> Result<bool, PhaseError> {
        let kill_wait = self.engine.settings.kill_wait;
        match begun {
            Begun::Host(target) => {
                let deadline = deadline_in(
                    target
                        .stop
                        .grace
                        .saturating_add(kill_wait.saturating_mul(2)),
                );
                let stopped =
                    stop::stop_target(self.engine, &mut self.journal, target, deadline, notes)?;
                Ok(stopped == Stopped::Stopped)
            }
            Begun::Containers(app) => {
                let deadline =
                    deadline_in(DEFAULT_STOP_GRACE.saturating_add(kill_wait.saturating_mul(2)));
                let containers = self.recorded_containers(app, None);
                stop::stop_containers(self.engine, &mut self.journal, app, &containers, deadline)
            }
        }
    }

    /// Stops what this operation started from nothing and the start in
    /// progress, after `error`, which ends the operation, and returns
    /// `error`. What it already restarted stays running. A failure of the stops is not
    /// returned, because `error` ended the operation first and the record
    /// keeps what was not stopped.
    fn abort(&mut self, error: PhaseError) -> PhaseError {
        let stops = self.stop_since(0, &mut StopsByApp::new(), &mut Vec::new());
        drop(stops);
        error
    }
}

/// The environment of [`Engine::left_alone`], which starts nothing and so
/// resolves nothing.
struct Unresolved;

impl EnvironmentSource for Unresolved {
    fn resolve(
        &self,
        _app: &AppName,
        process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, crate::env::EnvironmentError> {
        Err(crate::env::EnvironmentError::new(
            process.to_string(),
            "phase".to_owned(),
            "phase resolves no environment when it only reads which apps up leaves alone".into(),
        ))
    }
}
