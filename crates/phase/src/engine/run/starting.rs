//! The start of one host app, whose processes start one after another.
//!
//! [`Op::advance`] goes on with the start until a process has to be waited
//! for, so `up` can start other apps meanwhile. When a process fails to
//! start, the app's start stops what it started of that app and nothing
//! else.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::clock::{POLL_INTERVAL, pause};
use crate::engine::run::oneshot::Rerun;
use crate::engine::run::order::Chosen;
use crate::engine::run::start_process::{Begin, Step};
use crate::engine::run::stop::Target;
use crate::engine::run::waiting::Waiting;
use crate::engine::run::{Op, StopsByApp};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::{AppPlan, ProcessPlan};
use crate::report::{AppOutcome, Note, StartProblem, StartedBy};

/// How one app's start ended.
pub(super) enum AppStep {
    /// The app has this outcome.
    Done(AppOutcome, Vec<Note>),
    /// The caller cancelled the operation while the app started.
    Cancelled(Vec<Note>),
}

/// The environments that `restart` resolved before it stopped a process.
pub(super) type Fresh = BTreeMap<ProcessName, Box<dyn AppliedEnvironment>>;

/// The start of a host app in progress.
pub(super) struct Starting<'p> {
    /// The app.
    app: &'p AppPlan,
    /// Its processes that the start has not reached, the next one last.
    rest: Vec<&'p ProcessPlan>,
    /// The environments to start with. A process that it lacks has its
    /// environment resolved.
    fresh: Fresh,
    /// Whether a completed oneshot runs again.
    rerun: Rerun,
    /// The process that the start waits for.
    waiting: Option<Box<Waiting<'p>>>,
    /// The notes so far.
    notes: Vec<Note>,
    /// Whether the start began a process from nothing.
    any: bool,
    /// Whether the start replaced a running process.
    restarted: bool,
}

impl<'p> Starting<'p> {
    /// Returns the start of the processes of `choice`, which has begun
    /// none of them.
    pub(super) fn new(choice: &Chosen<'p>, fresh: Fresh, rerun: Rerun) -> Self {
        Self {
            app: choice.app,
            rest: choice.processes.iter().rev().copied().collect(),
            fresh,
            rerun,
            waiting: None,
            notes: Vec::new(),
            any: false,
            restarted: false,
        }
    }

    /// Returns how many processes the start has not reached.
    pub(super) const fn unreached(&self) -> usize {
        self.rest.len()
    }

    /// Leaves `time`, in which `up` could not look at the app, out of the
    /// ready timeout of the process that the start waits for.
    pub(super) fn put_off(&mut self, time: Duration) {
        if let Some(waiting) = &mut self.waiting {
            waiting.put_off(time);
        }
    }

    /// Returns the process that the start waits for, when it replaced a
    /// running one.
    pub(super) fn replacement(&self) -> Option<&Target> {
        self.waiting
            .as_ref()
            .filter(|waiting| waiting.replaces.is_some())
            .map(|waiting| &waiting.target)
    }

    /// Ends the start before its processes are ready, because the caller
    /// cancelled the operation, and returns the notes so far.
    pub(super) fn into_notes(self) -> Vec<Note> {
        self.notes
    }

    /// Ends the start because another app failed, and returns the app's
    /// outcome and notes. Its processes keep running.
    pub(super) fn left_waiting(mut self) -> (AppOutcome, Vec<Note>) {
        if let Some(waiting) = self.waiting.take() {
            if let Some(note) = waiting.replaces {
                self.notes.push(note);
                self.restarted = true;
            } else {
                self.any = true;
            }
        }
        (self.outcome(), self.notes)
    }

    /// Returns the outcome of the app from what the start did so far. An
    /// app that restarted a process is reported as restarted even if it
    /// also started another from nothing, so a host program that rolls back
    /// whole apps leaves the restarted process running.
    const fn outcome(&self) -> AppOutcome {
        if self.restarted {
            AppOutcome::Restarted
        } else if self.any {
            AppOutcome::Started
        } else {
            AppOutcome::AlreadyRunning
        }
    }
}

impl Op<'_, '_> {
    /// Starts the processes of the host app `choice` and waits for each,
    /// with the environments of `fresh`. A completed oneshot is left alone
    /// when `rerun` allows it, as the `oneshot` module says.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Op::advance`].
    pub(super) fn start_app(
        &mut self,
        choice: &Chosen<'_>,
        fresh: Fresh,
        rerun: Rerun,
    ) -> Result<AppStep, PhaseError> {
        let mut starting = Starting::new(choice, fresh, rerun);
        loop {
            if let Some(step) = self.advance(&mut starting)? {
                return Ok(step);
            }
            pause(POLL_INTERVAL);
        }
    }

    /// Looks at the process that `starting` waits for, and starts the
    /// processes after it for as long as none has to be waited for. It
    /// returns how the app's start ended, or `None` while a process is not
    /// ready yet.
    ///
    /// # Errors
    ///
    /// Returns the failures that end the whole operation:
    /// [`PhaseError::Environment`] and the errors of writing the record.
    pub(super) fn advance(
        &mut self,
        starting: &mut Starting<'_>,
    ) -> Result<Option<AppStep>, PhaseError> {
        let app = starting.app;
        loop {
            let (process, step) = if let Some(mut waiting) = starting.waiting.take() {
                let Some(step) = self.look(&mut waiting) else {
                    starting.waiting = Some(waiting);
                    return Ok(None);
                };
                let process = waiting.process;
                let step = self.finish_wait(*waiting, step, &mut starting.notes)?;
                (process, step)
            } else {
                let Some(process) = starting.rest.pop() else {
                    let notes = std::mem::take(&mut starting.notes);
                    return Ok(Some(AppStep::Done(starting.outcome(), notes)));
                };
                if self.leaves_oneshot(app, process, starting.rerun) {
                    continue;
                }
                let environment = starting.fresh.remove(&process.name);
                match self.start_process(app, process, environment, &mut starting.notes)? {
                    Begin::Waiting(waiting) => {
                        starting.waiting = Some(waiting);
                        continue;
                    }
                    Begin::Ended(step) => (process, step),
                }
            };
            let outcome = match step {
                Step::Ready | Step::Completed => {
                    starting.any = true;
                    continue;
                }
                Step::Restarted => {
                    starting.restarted = true;
                    continue;
                }
                Step::AlreadyRunning => continue,
                Step::Cancelled => {
                    let notes = std::mem::take(&mut starting.notes);
                    return Ok(Some(AppStep::Cancelled(notes)));
                }
                Step::Uncertain => {
                    let notes = std::mem::take(&mut starting.notes);
                    return Ok(Some(AppStep::Done(AppOutcome::StartUncertain, notes)));
                }
                Step::Left => AppOutcome::Left,
                Step::Failed(problem) => AppOutcome::failed(process.name.clone(), problem),
                Step::Unready(problem) => AppOutcome::failed_earlier(process.name.clone(), problem),
                Step::Errored(error) => AppOutcome::errored(&error),
            };
            let mut notes = std::mem::take(&mut starting.notes);
            let (own, others) = std::mem::take(&mut self.started)
                .into_iter()
                .partition(|super::Begun::Host(target)| target.app == app.name);
            self.started = others;
            self.stop_each(own, &mut StopsByApp::new(), &mut notes)?;
            return Ok(Some(AppStep::Done(outcome, notes)));
        }
    }

    /// Returns how many bytes the log of the host process of `app` that
    /// `outcome` says failed held when this operation started the process. It
    /// returns `None` when this operation did not start it, such as when its
    /// port was taken, because the record then tells of an older run.
    pub(super) fn log_start(&self, app: &AppName, outcome: &AppOutcome) -> Option<u64> {
        let AppOutcome::Failed {
            process,
            problem,
            started_by: StartedBy::ThisOperation,
        } = outcome
        else {
            return None;
        };
        if matches!(problem, StartProblem::PortTaken { .. }) {
            return None;
        }
        self.journal.record()?.host_pair(app, process).1?.log_start
    }
}
