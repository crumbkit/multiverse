//! Starts one host process, and records how it became ready, or how it
//! completed when it is a oneshot. The `waiting` module waits in between.
//!
//! Before each launch, `up` writes the process's keeper and entry back to
//! planned with no process, so a record that names a stopped or stale
//! process never stands for the new one. It pushes each process it
//! launches onto its list of what it started before it records the
//! process.

use crate::engine::host::follow::length;
use crate::engine::run::drift::Recorded;
use crate::engine::run::launch::NO_KEEPER;
use crate::engine::run::ports::{
    LookupFailed, PortHolder, UNREADABLE_HOLDER, listen, listener_unknown, port_holder,
};
use crate::engine::run::stop::Target;
use crate::engine::run::waiting::Waiting;
use crate::engine::run::{Begun, Op};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessKind, ProcessPlan, RunnerKind};
use crate::record::run::{Ended, Exit, Launching, Listen, ObjectKey, Ready, Started};
use crate::report::{Note, StartProblem};
use crate::sandbox::{self, Platform};

/// How one process's start ended.
pub(super) enum Step {
    /// The process is ready.
    Ready,
    /// The oneshot exited with status 0, and its keeper is stopped.
    Completed,
    /// A process that ran from another plan was stopped, and the process
    /// that replaced it is ready.
    Restarted,
    /// The process was already running, and ready or now ready, and is left
    /// alone.
    AlreadyRunning,
    /// A process that phase started survived an earlier stop, so phase
    /// leaves it and starts nothing in its place.
    Left,
    /// The process failed to start for this reason.
    Failed(StartProblem),
    /// A running process that an earlier operation started did not become
    /// ready for this reason. This operation did not stop it.
    Unready(StartProblem),
    /// A deadline passed, so phase does not know whether it is running.
    Uncertain,
    /// The caller cancelled the start.
    Cancelled,
    /// A failure that is not a start problem kept the process from
    /// starting.
    Errored(PhaseError),
}

/// How the beginning of one process's start ended.
pub(super) enum Begin<'p> {
    /// The start ended with this step.
    Ended(Step),
    /// The process runs, and `up` has to wait for it.
    Waiting(Box<Waiting<'p>>),
}

impl Op<'_, '_> {
    /// Starts `process` of `app` with `environment`, or with an
    /// environment it resolves. The caller waits for the process that it
    /// returns and then calls [`Op::finish_wait`].
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Environment`] when the environment cannot be
    /// resolved, and the errors of writing the record.
    pub(super) fn start_process<'p>(
        &mut self,
        app: &'p AppPlan,
        process: &'p ProcessPlan,
        environment: Option<Box<dyn AppliedEnvironment>>,
        notes: &mut Vec<Note>,
    ) -> Result<Begin<'p>, PhaseError> {
        let mut environment = environment;
        let mut replaces = None;
        match self.recorded(app, process) {
            Ok(Recorded::Nothing) => {}
            // A oneshot that still runs was started by an operation that
            // ended before it saw the exit, so nothing tells whether it
            // will complete, and phase leaves it.
            Ok(Recorded::Ours) if matches!(process.kind, ProcessKind::Oneshot { .. }) => {
                return Ok(Begin::Ended(Step::Left));
            }
            Ok(Recorded::Ours) => match self.drift(app, process) {
                Err(error) => return Ok(Begin::Ended(Step::Errored(error))),
                Ok(Some(note)) => {
                    match self.stop_for_change(app, process, &mut environment, notes)? {
                        Some(step) => return Ok(Begin::Ended(step)),
                        None => replaces = Some(note),
                    }
                }
                Ok(None) => {
                    if let Some(step) = self.finish_start(app, process, notes)? {
                        return Ok(Begin::Ended(step));
                    }
                }
            },
            Ok(Recorded::Left) => return Ok(Begin::Ended(Step::Left)),
            Ok(Recorded::Unverified(group)) => {
                notes.push(Note::group_unverified(process.name.clone(), group));
                return Ok(Begin::Ended(Step::Left));
            }
            Ok(Recorded::Unknown) => {
                return Ok(Begin::Ended(Step::Errored(PhaseError::ProcessTable {
                    message: format!(
                        "phase may not read the process that the run record names for {}/{}, so it cannot tell whether it runs",
                        app.name, process.name
                    ),
                })));
            }
            Err(error) => return Ok(Begin::Ended(Step::Errored(error))),
        }
        let listen = listen(app, process);
        if let Some(listen) = &listen
            && let Some(problem) = self.port_before_launch(process, listen, notes)
        {
            return Ok(Begin::Ended(Step::Failed(problem)));
        }
        let environment = match environment {
            Some(environment) => crate::env::require(process.required_env(), environment.as_ref())
                .map(|()| environment),
            None => {
                crate::env::resolve_required(self.env, &app.name, process, self.deadlines.ready)
            }
        }
        .map_err(|source| PhaseError::Environment {
            app: app.name.clone(),
            source,
        })?;
        let values = match self.launch_values(app, process) {
            Ok(values) => values,
            Err(error) => return Ok(Begin::Ended(Step::Errored(error))),
        };
        self.journal.launching(
            &app.name,
            &process.name,
            &Launching {
                plan_hash: self.plan_hash.clone(),
                part_hash: self.launch_part(app, process),
                values,
                stop: process.stop,
                listen: listen.clone(),
                restart: process.restart.clone(),
                sandbox: sandbox::sandboxing(app, &sandbox::platform()),
                oneshot: self.oneshot_launch(app, process),
                log_start: length(
                    &self
                        .engine
                        .log_path(&self.workspace, &app.name, &process.name),
                ),
            },
        )?;
        let (keeper, started, end, lines) =
            match self.launch(app, process, environment.as_ref(), notes)? {
                Ok(launched) => launched,
                Err(step) => return Ok(Begin::Ended(step)),
            };
        let target = Target {
            app: app.name.clone(),
            process: process.name.clone(),
            keeper: Some(keeper.clone()),
            host: Some(started.clone()),
            stop: process.stop,
            listen,
        };
        self.started.push(Begun::Host(target.clone()));
        self.journal.started(
            &ObjectKey::Process(app.name.clone(), process.name.clone()),
            Started::Host(started),
        )?;
        let mut waiting = Waiting::new(
            app,
            process,
            target,
            environment,
            (end, lines),
            self.engine.settings.start_grace,
        );
        waiting.replaces = replaces;
        Ok(Begin::Waiting(Box::new(waiting)))
    }

    /// Records what `step`, which ended the wait for `waiting`, says about
    /// the process, and returns the step that ends its start. A process that
    /// is ready also has to hold its own port.
    ///
    /// # Errors
    ///
    /// Returns the errors of writing the record and of stopping the keeper
    /// of a completed oneshot.
    pub(super) fn finish_wait(
        &mut self,
        waiting: Waiting<'_>,
        step: Step,
        notes: &mut Vec<Note>,
    ) -> Result<Step, PhaseError> {
        let Waiting {
            app,
            process,
            target,
            replaces,
            ..
        } = waiting;
        if matches!(step, Step::Completed) {
            return self.complete(app, process, &target, notes);
        }
        if let Step::Failed(StartProblem::Exited { code, .. }) = &step
            && let Some(message) = denial_hint(app, *code)
        {
            notes.push(Note::sandboxed(process.name.clone(), message));
        }
        if let Step::Failed(StartProblem::Exited { code, signal, .. }) = &step {
            // The keeper cannot record the end while this operation holds
            // the lifecycle lock, so the engine records what the keeper's
            // end line said. The stop that follows keeps it, and `status`
            // shows the process as exited.
            let exit = code.map(Exit::Code).or(signal.map(Exit::Signal));
            self.journal.ending(
                &ObjectKey::Process(app.name.clone(), process.name.clone()),
                Ended::by_itself(exit),
            )?;
        }
        if let (Step::Ready, Some(listen), Some(host)) = (&step, &target.listen, &target.host)
            && let Some(problem) = self.foreign_listener(process, listen, host.group, notes)
        {
            return Ok(Step::Failed(problem));
        }
        if matches!(step, Step::Ready) {
            // The process has no restarts yet. A restart by the keeper
            // after the readiness wait is recorded only once this
            // operation releases the lifecycle lock, and that record
            // replaces this readiness.
            self.journal.ready(
                &ObjectKey::Process(app.name.clone(), process.name.clone()),
                Ready::now(0),
            )?;
            if let Some(note) = replaces {
                // The new process is ready, so a later failure of this
                // operation leaves it running in place of the old one.
                self.forget_begun(&target);
                notes.push(note);
                return Ok(Step::Restarted);
            }
        }
        Ok(step)
    }

    /// Stops the running `process` of `app`, whose part of the plan or whose
    /// values changed, and leaves its new environment in `environment`. It returns the step
    /// that ends the start, or `None` once nothing of the process is left.
    ///
    /// The environment is resolved and its compared values are digested
    /// before the stop, so a resolver or a digest that fails leaves the
    /// running process alone, as it leaves a container that `up` would
    /// replace.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::Environment`] when the environment cannot be
    /// resolved, and the errors of the stop.
    fn stop_for_change(
        &mut self,
        app: &AppPlan,
        process: &ProcessPlan,
        environment: &mut Option<Box<dyn AppliedEnvironment>>,
        notes: &mut Vec<Note>,
    ) -> Result<Option<Step>, PhaseError> {
        if environment.is_none() {
            *environment = Some(
                crate::env::resolve_required(self.env, &app.name, process, self.deadlines.ready)
                    .map_err(|source| PhaseError::Environment {
                        app: app.name.clone(),
                        source,
                    })?,
            );
        }
        if let Err(error) = self.launch_values(app, process) {
            return Ok(Some(Step::Errored(error)));
        }
        if let Some(step) = self.refused_before_stop(app, process) {
            return Ok(Some(step));
        }
        self.stop_drifted(app, process, notes)
    }

    /// Returns why the ready `process`, which runs in the group `group`,
    /// failed to start: another process listens on its port `listen`. It
    /// notes a listener that phase cannot find.
    pub(super) fn foreign_listener(
        &self,
        process: &ProcessPlan,
        listen: &Listen,
        group: u32,
        notes: &mut Vec<Note>,
    ) -> Option<StartProblem> {
        match port_holder(self.engine.host, group, listen.port, LookupFailed::Report) {
            PortHolder::Free | PortHolder::Group(_) => {}
            PortHolder::Other(Some(pid)) => {
                return Some(StartProblem::foreign_listener(
                    listen.name.clone(),
                    vec![pid],
                ));
            }
            PortHolder::Other(None) => notes.push(Note::listener_unknown(
                process.name.clone(),
                listen.name.clone(),
                UNREADABLE_HOLDER.to_owned(),
            )),
            PortHolder::Unknown(error) => notes.push(listener_unknown(process, listen, &error)),
        }
        None
    }

    /// Returns the step that ends the start of the running `process` of
    /// `app` before phase stops it, or `None` when nothing checkable keeps
    /// its new launch from starting: a sandbox that cannot be built, or a
    /// port that a process outside the running one holds.
    fn refused_before_stop(&self, app: &AppPlan, process: &ProcessPlan) -> Option<Step> {
        let unstartable = |reason: String| {
            Step::Errored(PhaseError::KeeperUnstartable {
                app: app.name.clone(),
                process: process.name.clone(),
                reason,
            })
        };
        let Some(command) = self.engine.settings.keeper else {
            return Some(unstartable(NO_KEEPER.to_owned()));
        };
        if let Err(error) = self.sandbox(app, process, command) {
            return Some(unstartable(error.to_string()));
        }
        let listen = listen(app, process)?;
        let group = self.journal.record().map_or(0, |record| {
            let (_, entry) = record.host_pair(&app.name, &process.name);
            entry
                .and_then(|entry| entry.host.as_ref())
                .map_or(0, |host| host.group)
        });
        match port_holder(self.engine.host, group, listen.port, LookupFailed::Bind) {
            PortHolder::Other(pid) => Some(Step::Failed(StartProblem::port_taken(
                listen.name,
                pid.into_iter().collect(),
            ))),
            // The check after the stop reports a holder it cannot find.
            PortHolder::Free | PortHolder::Group(_) | PortHolder::Unknown(_) => None,
        }
    }
}

/// Returns where the sandbox's denials show for a process of `app` that
/// exited with `code` before it was ready, or `None` when phase applied no
/// sandbox to it. Linux reports a process under Landlock as unsandboxed,
/// but Landlock can still deny it an access, so the note names Landlock.
/// The process may have ended for another reason, so the note says only
/// that a denial may be why.
fn denial_hint(app: &AppPlan, code: Option<i32>) -> Option<String> {
    if app.runner != RunnerKind::Host
        || app.permissions.is_none()
        || !matches!(sandbox::platform(), Platform::Available(_))
    {
        return None;
    }
    let kind = if cfg!(target_os = "linux") {
        "Landlock"
    } else {
        "Seatbelt"
    };
    if code == Some(i32::from(sandbox::SANDBOX_REFUSED)) {
        return Some(format!(
            "the process was to run under {kind}, and its log may say why the sandbox or the program could not start"
        ));
    }
    Some(if kind == "Seatbelt" {
        "the process ran under Seatbelt, which may have denied an access it needed: Seatbelt fails each access it denies with \"Operation not permitted\", and `log show --last 5m --style compact --predicate 'sender == \"Sandbox\"'` lists the denials".to_owned()
    } else {
        "the process ran under Landlock, which may have denied an access it needed: Landlock fails each access it denies with \"Permission denied\" or \"Operation not permitted\"".to_owned()
    })
}
