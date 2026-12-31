//! The builds of `mxv up` and `mxv restart` and the signal that interrupts
//! them or the start of their units.
//!
//! A [`Building`] holds the admission that opens the builds' cancel flag to
//! mxv's signals. The flag passes from the builds to the start of the units
//! inside their proof. The work stays open
//! from the builds' place until the units have started, so a signal during
//! either stops what the command started, and mxv ends with 128 plus the
//! signal.

use std::process::ExitCode;

use crumbkit::{Document, Run};
use multiverse::{
    BuildEnd, BuildStop, BuildsPassed, Manifest, ProcessStatus, SecretFailure, Starting,
    WorkspaceLock,
};

use super::{Context, STARTED_TEXT, Started, StartedRows};
use crate::admission::{Deadband, Gate};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::grants::Waits;
use crate::run_failures::RunFailure;

#[cfg(test)]
mod tests;

/// The signal that interrupted a command's builds or the start of its
/// units, which ends mxv with 128 plus its number and prints no document.
#[derive(Debug)]
pub(crate) struct Interrupted {
    /// The signal's number.
    signal: i32,
}

impl Interrupted {
    /// Notes the interruption in the usage log and returns the exit code
    /// that mxv ends with, 128 plus the signal's number.
    pub(crate) fn finish(self) -> ExitCode {
        crumbkit::events::interrupted();
        crumbkit::events::ended(u8::try_from(128 + self.signal).unwrap_or(u8::MAX), None)
    }
}

/// Prints `result` as [`crumbkit::finish`] does, or ends with 128 plus the
/// signal that interrupted the command, and returns the exit code.
pub(crate) fn finish_interruptible(
    output: Run,
    document: Document<Started>,
    result: Result<Result<StartedRows, Interrupted>, crumbkit::Error>,
) -> ExitCode {
    match result {
        Ok(Err(interrupted)) => interrupted.finish(),
        Ok(Ok(StartedRows::Document(rows))) => {
            crumbkit::finish(output, document, Ok::<_, crumbkit::Error>(rows))
        }
        Ok(Ok(StartedRows::Text(rows))) => {
            crumbkit::finish(output, STARTED_TEXT, Ok::<_, crumbkit::Error>(rows))
        }
        Err(error) => crumbkit::finish(output, document, Err::<Started, _>(error)),
    }
}

/// How the builds of one command ended when none failed.
#[derive(Debug)]
pub(super) enum Built<'lock> {
    /// Every build passed, and the units can start.
    Passed(BuildsPassed<'lock>),
    /// Every unit that the command names lacks a secret or needs a unit that
    /// does, so nothing was built and nothing may start.
    Refused {
        /// The units that need one that lacks a secret.
        statuses: Vec<ProcessStatus>,
        /// The units that lack one.
        withheld: Vec<SecretFailure>,
    },
}

/// The builds of one command and the start of its units, which the cancel
/// flag that the builds' proof carries stops.
pub(super) struct Building {
    /// The admission that waits for the builds' place and opens the work
    /// to mxv's signals.
    admission: Deadband,
}

impl Building {
    /// Returns the builds of the command of `context`, run in `environment`.
    pub(super) fn new(environment: &Environment, context: &Context) -> Self {
        Self {
            admission: Deadband::new(environment)
                .restarting(context.restart)
                .gated(Gate::of(true, context.now)),
        }
    }

    /// Runs the builds of the context's processes through deadband, and
    /// returns the proof that they passed, the units that lack a secret when
    /// no named unit is left to build, the signal that interrupted them, or
    /// the failure of the first one that did not pass. Nothing has
    /// stopped or started when it returns. The secrets are read before the
    /// builds, and what changed meanwhile after them. No work is open to the
    /// signals during either read, so a Ctrl-C ends mxv at once while
    /// 1Password waits for its unlock. Once they pass, a signal that
    /// cancels a build stops the start that follows, until
    /// [`Building::started`].
    pub(super) fn build<'lock>(
        &mut self,
        context: &mut Context,
        lock: &'lock WorkspaceLock,
        manifest: &Manifest,
    ) -> Result<Result<Built<'lock>, Interrupted>, crumbkit::Error> {
        let starting = if context.restart {
            Starting::restart(&context.processes)
        } else {
            Starting::up(&context.processes)
        };
        let workspace = context.workspace.name.to_string();
        let end = context
            .runs
            .build(
                lock,
                &context.store,
                &mut context.workspace,
                manifest,
                &starting,
                &mut self.admission,
            )
            .map_err(MxvFailure::from)?;
        let (process, why) = match end {
            BuildEnd::Passed(mut passed) => {
                if let Some(signal) = self.admission.interrupted() {
                    return Ok(Err(Interrupted { signal }));
                }
                context
                    .runs
                    .refresh_secrets(
                        &mut passed,
                        &context.store,
                        &mut context.workspace,
                        manifest,
                        &starting,
                        &mut self.admission,
                    )
                    .map_err(MxvFailure::from)?;
                self.admission.cancel_until_started(passed.cancel());
                return Ok(Ok(Built::Passed(passed)));
            }
            BuildEnd::Refused { statuses, withheld } => {
                return Ok(Ok(Built::Refused { statuses, withheld }));
            }
            BuildEnd::Stopped { process, why } => (process, why),
            BuildEnd::UnknownProcess(process) => {
                return Err(RunFailure::UnknownProcess { workspace, process }.into());
            }
            BuildEnd::Unrunnable(unrunnable) => {
                return Err(
                    RunFailure::unrunnable_start(workspace, unrunnable, context.now).into(),
                );
            }
            BuildEnd::NotGranted {
                permissions,
                secrets,
            } => {
                let waits = Waits::refused(
                    &context.runs,
                    &context.workspace,
                    manifest,
                    permissions,
                    secrets,
                );
                let start = context.starting();
                return Err(RunFailure::not_granted(&workspace, &waits, false, start).into());
            }
        };
        let interrupted = self.admission.interrupted();
        Err(match why {
            BuildStop::Failed { code, signal } => RunFailure::BuildFailed {
                workspace,
                process,
                code,
                signal,
            },
            BuildStop::Unstartable { reason } => RunFailure::BuildUnstartable {
                workspace,
                process,
                reason,
            },
            BuildStop::TimedOut { waited } => RunFailure::BuildTimedOut {
                workspace,
                process,
                seconds: waited.as_secs(),
            },
            // Only the signal module sets the flag that interrupts a build,
            // after it records the signal, so a signal is always recorded
            // here. A build stopped with none recorded did not pass.
            BuildStop::Interrupted => match interrupted {
                Some(signal) => return Ok(Err(Interrupted { signal })),
                None => RunFailure::BuildFailed {
                    workspace,
                    process,
                    code: None,
                    signal: None,
                },
            },
        }
        .into())
    }

    /// Closes the work once the units' start has returned `result`, and
    /// returns the signal that interrupted the start in place of a failed
    /// `result`. A signal that arrived after every unit started leaves
    /// `result` as it is, because nothing was stopped.
    pub(super) fn started<T>(
        mut self,
        result: Result<T, crumbkit::Error>,
    ) -> Result<Result<T, Interrupted>, crumbkit::Error> {
        match (self.admission.interrupted(), result) {
            (_, Ok(started)) => Ok(Ok(started)),
            (Some(signal), Err(_)) => Ok(Err(Interrupted { signal })),
            (None, Err(error)) => Err(error),
        }
    }

    /// Closes the work as [`Building::started`] does, for a command that
    /// goes on to run a task. Any signal is returned in place of `result`,
    /// also one that arrived after every unit had started, because the
    /// person asked mxv to stop and the task must not run.
    pub(super) fn started_for_task<T>(
        mut self,
        result: Result<T, crumbkit::Error>,
    ) -> Result<Result<T, Interrupted>, crumbkit::Error> {
        unless_interrupted(self.admission.interrupted(), result)
    }
}

/// Returns the interruption by `signal`, or `result` when it is `None`.
fn unless_interrupted<T>(
    signal: Option<i32>,
    result: Result<T, crumbkit::Error>,
) -> Result<Result<T, Interrupted>, crumbkit::Error> {
    match signal {
        Some(signal) => Ok(Err(Interrupted { signal })),
        None => result.map(Ok),
    }
}
