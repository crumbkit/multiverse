//! Finishes the start of a process that an earlier operation started and
//! never saw ready, as when a `SIGKILL` ended it during the readiness wait.
//!
//! `up` waits for such a process as it waits for one that it started, and
//! records the readiness, so a later `up` leaves the process alone at once. It
//! starts and stops nothing: a process that does not become ready fails the
//! `up` and keeps running, because this operation did not start it. The wait
//! reads the log from where the record says that this start began. A record
//! that an older phase wrote does not say so, and then a ready line of an
//! earlier start in the same log counts too.

use std::collections::BTreeSet;
use std::process::Command;
use std::time::SystemTime;

use crate::engine::keeper::AppEnd;
use crate::engine::run::Op;
use crate::engine::run::start_process::Step;
use crate::engine::run::stop::target_of;
use crate::engine::run::waiting::Waiting;
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::plan::probe::ProbeCheck;
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::process::Identity;
use crate::record::run::{EntryState, ObjectKey, Ready};
use crate::report::{Note, StartProblem};

impl Op<'_, '_> {
    /// Reports whether the running `process` of `app` still has to become
    /// ready, because the record holds no readiness for its current run. A
    /// keeper whose process has ended, and which waits to restart it, has
    /// nothing that could become ready, so `up` leaves it alone.
    ///
    /// # Errors
    ///
    /// Returns the errors of reading the process table.
    pub(super) fn unready(&self, app: &AppPlan, process: &ProcessPlan) -> Result<bool, PhaseError> {
        let entry = self
            .journal
            .record()
            .and_then(|record| record.host_pair(&app.name, &process.name).1);
        let Some(entry) = entry.filter(|entry| !entry.observed_ready()) else {
            return Ok(false);
        };
        match entry.host.as_ref().filter(|_| entry.live()) {
            Some(host) => Ok(self.engine.host.identity(host)? == Identity::Ours),
            // The operation died after the keeper started and before the
            // record named its process.
            None => Ok(entry.state == EntryState::Planned),
        }
    }

    /// Reports whether `up` would wait for the running `process` of `app`
    /// with a command, which gets the process's environment.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Op::unready`].
    pub(super) fn waits_with_environment(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
    ) -> Result<bool, PhaseError> {
        Ok(runs_command(process) && self.unready(app, process)?)
    }

    /// Waits until the running `process` of `app` is ready when no earlier
    /// operation saw it, as the module docs say, and records the readiness.
    /// It returns `None` when the record names only a keeper and that keeper
    /// ends, as one does whose operation died before it let the keeper
    /// start the process. Nothing of the process runs then, so `up` starts
    /// it.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Environment`] when the environment that a
    /// command probe needs cannot be resolved, and the errors of reading the
    /// process table and of writing the record.
    pub(super) fn finish_start(
        &mut self,
        app: &AppPlan,
        process: &ProcessPlan,
        notes: &mut Vec<Note>,
    ) -> Result<Option<Step>, PhaseError> {
        if !self.unready(app, process)? {
            return Ok(Some(Step::AlreadyRunning));
        }
        let found = self.journal.record().and_then(|record| {
            let (keeper, entry) = record.host_pair(&app.name, &process.name);
            let target = target_of(keeper, entry)?;
            let entry = entry?;
            Some((target, entry.restarts, entry.log_start.unwrap_or_default()))
        });
        let Some((target, restarts, log_start)) = found else {
            return Ok(Some(Step::AlreadyRunning));
        };
        let environment: Box<dyn AppliedEnvironment> = if runs_command(process) {
            crate::env::resolve_required(self.env, &app.name, process, self.deadlines.ready)
                .map_err(|source| PhaseError::Environment {
                    app: app.name.clone(),
                    source,
                })?
        } else {
            Box::new(NoValues)
        };
        let log = self
            .engine
            .log_path(&self.workspace, &app.name, &process.name);
        let lines = match self.engine.host.follow_log(&log, log_start) {
            Ok(lines) => lines,
            Err(error) => return Ok(Some(Step::Errored(error))),
        };
        // The keeper gave its end line to the operation that started it. It
        // records the end itself once this operation releases the lock, as
        // the `recorded_end` module says.
        let end = AppEnd::default();
        let mut waiting = Waiting::new(
            app,
            process,
            target.clone(),
            environment,
            (end, lines),
            self.engine.settings.start_grace,
        );
        let step = self.wait_for(&mut waiting);
        if target.host.is_none() && matches!(step, Step::Failed(StartProblem::Exited { .. })) {
            return Ok(None);
        }
        if let Step::Failed(problem) = step {
            if matches!(problem, StartProblem::Exited { .. }) {
                self.ended.push(target);
            }
            return Ok(Some(Step::Unready(problem)));
        }
        if !matches!(step, Step::Ready) {
            return Ok(Some(step));
        }
        if let (Some(host), Some(listen)) = (&target.host, &target.listen)
            && let Some(problem) = self.foreign_listener(process, listen, host.group, notes)
        {
            return Ok(Some(Step::Unready(problem)));
        }
        self.journal.ready(
            &ObjectKey::Process(app.name.clone(), process.name.clone()),
            Ready::now(restarts),
        )?;
        Ok(Some(Step::AlreadyRunning))
    }
}

/// Reports whether the readiness probe of `process` runs a command.
fn runs_command(process: &ProcessPlan) -> bool {
    process
        .ready
        .as_ref()
        .is_some_and(|probe| matches!(probe.check, ProbeCheck::Command { .. }))
}

/// The environment of a wait whose probe reads none.
struct NoValues;

impl AppliedEnvironment for NoValues {
    fn names(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, _command: &mut Command, _reference: &dyn Fn(&str) -> Option<String>) {}
}
