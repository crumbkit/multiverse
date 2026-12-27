//! What an `up` would do, read from the run record and the process table.
//!
//! These reads take the lifecycle lock, write nothing and start no process.
//! An answer holds only while nothing else starts or stops the workspace's
//! apps, so a host program that acts on one keeps its own lock meanwhile. A
//! process may still end by itself between the read and the `up`.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::cancel::Cancel;
use crate::clock::deadline_in;
use crate::engine::run::drift::Recorded;
use crate::engine::run::oneshot::Rerun;
use crate::engine::run::order::{Chosen, choose};
use crate::engine::run::{Engine, Op, app_ports, app_writes};
use crate::env::EnvironmentSource;
use crate::error::PhaseError;
use crate::name::AppName;
use crate::phase::UpDeadlines;
use crate::plan::{Plan, ProcessKind, RunnerKind};
use crate::record::run::PlanHash;
use crate::record::store::{Journal, RunStore};
use crate::select::{Selection, Target};

/// How long a read gives an environment source to resolve the values that
/// phase compares. The source reads no secret, so it waits on nothing.
const COMPARE_WAIT: Duration = Duration::from_secs(5);

/// An app that an `up` would act on, which
/// [`Phase::pending`](crate::Phase::pending) returns.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pending {
    /// The app.
    pub app: AppName,
    /// What `up` would do with it.
    pub why: PendingWhy,
}

/// What an `up` would do with an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PendingWhy {
    /// It would start a process of the app, or run a oneshot of it.
    Start,
    /// It would stop a running process of the app, whose part of the plan
    /// or whose compared values changed, and start it again.
    Restart,
    /// It would wait until a running process of the app is ready, which no
    /// earlier operation saw, as after a start that a `SIGKILL` cut off.
    Wait,
}

impl Engine<'_> {
    /// Returns the host apps of `plan` that `up` would leave alone: every
    /// process of the app is a long-running one that phase's record names
    /// as running and as its own, and the entry records the hash of the
    /// process's current part of the plan and the digest of its current
    /// compared values. `up` resolves only the compared values of such an
    /// app, so a caller can skip reading its secrets. A process whose values
    /// phase fails to compare, which `up` reports, one that
    /// `up` waits for with a command, which gets the environment, a oneshot, a
    /// process left stopping, and one whose group phase cannot vouch for
    /// leave their app out. It takes the lifecycle lock while it reads the
    /// record. It writes nothing but the key of the digests, when the record
    /// holds a digest and the key file is missing.
    ///
    /// # Errors
    ///
    /// Returns the errors of taking the lock, of reading the record and of
    /// reading the process table.
    pub(crate) fn left_alone(
        &self,
        plan: &Plan,
        env: &dyn EnvironmentSource,
    ) -> Result<BTreeSet<AppName>, PhaseError> {
        self.reading(plan, env, |op| {
            let mut left = BTreeSet::new();
            for app in plan.apps() {
                if app.runner != RunnerKind::Host || app.processes.is_empty() {
                    continue;
                }
                let mut alone = true;
                for process in &app.processes {
                    alone = !matches!(process.kind, ProcessKind::Oneshot { .. })
                        && matches!(op.recorded(app, process)?, Recorded::Ours)
                        && matches!(op.drift(app, process), Ok(None))
                        && !op.waits_with_environment(app, process)?;
                    if !alone {
                        break;
                    }
                }
                if alone {
                    left.insert(app.name.clone());
                }
            }
            Ok(left)
        })
    }

    /// Returns each of `apps` that `up` would act on, and what it would do,
    /// in the order in which `up` starts them. It takes the lifecycle lock
    /// while it reads the record and writes what [`Engine::left_alone`]
    /// writes.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::UnknownTarget`] when `apps` names an app that
    /// `plan` lacks, the errors of [`Engine::left_alone`], and the errors of
    /// comparing the values of a running process, which `up` would report.
    pub(crate) fn pending(
        &self,
        plan: &Plan,
        apps: &[AppName],
        env: &dyn EnvironmentSource,
    ) -> Result<Vec<Pending>, PhaseError> {
        // An empty selection would mean every app.
        if apps.is_empty() {
            return Ok(Vec::new());
        }
        let targets = apps
            .iter()
            .map(|app| Target {
                app: app.clone(),
                process: None,
            })
            .collect();
        let chosen = choose(plan, &Selection::only(targets), true)?;
        self.reading(plan, env, |op| {
            let mut pending: Vec<Pending> = Vec::new();
            for choice in &chosen {
                if let Some(why) = op.pending_app(choice, &pending)? {
                    pending.push(Pending {
                        app: choice.app.name.clone(),
                        why,
                    });
                }
            }
            pending.retain(|pending| apps.contains(&pending.app));
            Ok(pending)
        })
    }

    /// Passes `read` an operation on `plan` that holds the lifecycle lock
    /// and asks `env` only for the values that phase compares, and returns
    /// what `read` returned.
    fn reading<T>(
        &self,
        plan: &Plan,
        env: &dyn EnvironmentSource,
        read: impl FnOnce(&Op<'_, '_>) -> Result<T, PhaseError>,
    ) -> Result<T, PhaseError> {
        let store = RunStore::new(self.settings.state_dir);
        let journal = Journal::open(&store, plan.id(), self.settings.lock_wait)?;
        let cancel = Cancel::new();
        let at = deadline_in(COMPARE_WAIT);
        let op = Op {
            engine: self,
            workspace: plan.id().clone(),
            plan_hash: PlanHash::new(plan.digest()),
            journal,
            env,
            deadlines: UpDeadlines::new(at, at),
            cancel: &cancel,
            started: Vec::new(),
            ports: app_ports(plan),
            workspace_paths: plan.workspace_paths().clone(),
            writes: app_writes(plan, self.settings.state_dir),
            ended: Vec::new(),
        };
        read(&op)
    }
}

impl Op<'_, '_> {
    /// Returns what `up` would do with the app of `choice`, or `None` when
    /// it would leave the app alone. `earlier` holds what `up` would do with
    /// the apps before it.
    ///
    /// A oneshot runs again when an app that it depends on is in `earlier`.
    /// The record cannot say so yet, because it still names the run of the
    /// dependency that `up` is about to replace. A dependency that `up` only
    /// waits for keeps its run, so it changes nothing. A process group that phase
    /// cannot vouch for counts as a start, which `up` then refuses. Only
    /// Docker knows whether a container runs as planned, so a container app
    /// counts as a start.
    fn pending_app(
        &self,
        choice: &Chosen<'_>,
        earlier: &[Pending],
    ) -> Result<Option<PendingWhy>, PhaseError> {
        let app = choice.app;
        if app.runner == RunnerKind::Container {
            return Ok(Some(PendingWhy::Start));
        }
        let depended = earlier
            .iter()
            .filter(|pending| pending.why != PendingWhy::Wait)
            .any(|pending| app.depends.contains(&pending.app));
        let mut why = None;
        for process in &choice.processes {
            if self.leaves_oneshot(app, process, Rerun::Up)
                && (!depended || process.kind == ProcessKind::oneshot(true))
            {
                continue;
            }
            let running = process.kind == ProcessKind::LongRunning
                && matches!(self.recorded(app, process)?, Recorded::Ours);
            // `up` reports an app that it restarted a process of as
            // restarted, whatever else it started of it.
            why = match why {
                Some(PendingWhy::Restart) => why,
                _ if !running => Some(PendingWhy::Start),
                _ if self.drift(app, process)?.is_some() => Some(PendingWhy::Restart),
                None if self.unready(app, process)? => Some(PendingWhy::Wait),
                _ => why,
            };
        }
        Ok(why)
    }
}
