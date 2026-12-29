//! Runs one build command after another, each in its process's context,
//! and says why one did not pass.

use std::sync::Arc;
use std::time::Instant;

use phase::keeper::SANDBOX_REFUSED;
use phase::{
    Cancel, ChildStatus, ExecFinished, ExecIo, ExecOutcome, ExecRequest, PhaseError, VariableName,
    WorkspaceId,
};

use super::output::BuildOutput;
use super::{Admission, BuildStop};
use crate::clock;
use crate::error::Error;
use crate::manifest::Command;
use crate::phase_plan::Built;
use crate::runs::Runs;
use crate::runs::phased::exec::EXEC_WAIT;
use crate::runs::phased::{app, main_process};

/// One build of a command.
pub(super) struct Step<'a> {
    /// The process that the build belongs to.
    pub(super) process: &'a str,
    /// The build's program and arguments.
    pub(super) command: &'a Command,
    /// Whether the build waits for a place from the job limiter.
    pub(super) gate: bool,
}

/// What the builds of one command run with.
pub(super) struct Builds<'a> {
    /// The run files and the phase that run the builds.
    pub(super) runs: &'a Runs,
    /// The workspace's stable id.
    pub(super) id: &'a WorkspaceId,
    /// The workspace's plan and its variables.
    pub(super) built: &'a Built,
    /// The variables of the place.
    pub(super) variables: &'a [(VariableName, String)],
    /// Where each build's output is copied.
    pub(super) admission: &'a dyn Admission,
    /// The flag that stops the build that runs.
    pub(super) cancel: &'a Cancel,
    /// The time at which phase stops the build that runs, and after which
    /// no build starts.
    pub(super) deadline: Instant,
    /// When the builds' time started.
    pub(super) started: Instant,
}

/// Returns the words of the job that the limiter shows for `steps`: each
/// process's name and its command.
pub(super) fn job_text(steps: &[Step<'_>]) -> String {
    steps
        .iter()
        .map(|step| format!("{}: {}", step.process, step.command.words().join(" ")))
        .collect::<Vec<_>>()
        .join("; ")
}

impl Builds<'_> {
    /// Runs the build `step`, and returns `None` when it passed.
    pub(super) fn run(&self, step: &Step<'_>) -> Result<Option<BuildStop>, Error> {
        if let Some(stopped) = self.stopped() {
            return Ok(Some(stopped));
        }
        let (Some(app), Some(process)) = (app(step.process), main_process()) else {
            return Ok(Some(BuildStop::Unstartable {
                reason: "the process's name is not one that phase can run".to_owned(),
            }));
        };
        let Ok(output) = BuildOutput::start(self.admission.output()) else {
            return Ok(Some(BuildStop::Unstartable {
                reason: "mxv could not start the thread that copies the build's output".to_owned(),
            }));
        };
        let sandboxed = self
            .runs
            .phase
            .exec_sandboxed(&self.built.plan, &app, &process)
            .unwrap_or(false);
        let request = ExecRequest::new(
            app,
            process,
            step.command.words().to_vec(),
            self.copied_to(&output),
        )
        .with_variables(self.variables.to_vec())
        .with_deadline(self.deadline);
        let ended = self.runs.phase.exec(
            &self.built.plan,
            request,
            &self.built.environment,
            clock::now() + EXEC_WAIT,
            self.cancel,
        );
        if let Ok(finished) = &ended
            && finished.survivors()
        {
            let line = format!(
                "mxv stopped processes that the build of {} left running.\n",
                step.process
            );
            output.add(line.into_bytes(), self.deadline, self.cancel);
        }
        output.finish();
        match ended {
            Ok(finished) => Ok(self.ended(&finished, sandboxed)),
            Err(PhaseError::ExecUnstartable { reason, .. }) => {
                Ok(Some(BuildStop::Unstartable { reason }))
            }
            Err(other) => Err(self.runs.phase_error(self.id, other)),
        }
    }

    /// Returns why the build that ended as `finished` did not pass, or
    /// `None` when it passed. `sandboxed` says whether it ran under the
    /// sandbox, whose launcher exits with [`SANDBOX_REFUSED`] when it cannot
    /// start the build.
    fn ended(&self, finished: &ExecFinished, sandboxed: bool) -> Option<BuildStop> {
        match (finished.outcome(), finished.status()) {
            (ExecOutcome::TimedOut, _) => Some(BuildStop::TimedOut {
                waited: self.started.elapsed(),
            }),
            (ExecOutcome::Cancelled, _) => Some(BuildStop::Interrupted),
            (_, ChildStatus::Code(0)) => self.stopped(),
            (_, ChildStatus::Code(code)) if sandboxed && code == i32::from(SANDBOX_REFUSED) => {
                Some(BuildStop::Unstartable {
                    reason: format!(
                        "the sandbox's launcher exited with {SANDBOX_REFUSED}, so it could not apply the sandbox or start the program, and the build's output says why"
                    ),
                })
            }
            (_, ChildStatus::Code(code)) => Some(BuildStop::Failed {
                code: Some(code),
                signal: None,
            }),
            (_, ChildStatus::Signal(signal)) => Some(BuildStop::Failed {
                code: None,
                signal: Some(signal),
            }),
            (_, _) => Some(BuildStop::Failed {
                code: None,
                signal: None,
            }),
        }
    }

    /// Returns why the builds must stop now, or `None`: the deadline has
    /// passed, or the person interrupted them.
    pub(super) fn stopped(&self) -> Option<BuildStop> {
        if clock::now() >= self.deadline {
            Some(BuildStop::TimedOut {
                waited: self.started.elapsed(),
            })
        } else if self.cancel.is_cancelled() {
            Some(BuildStop::Interrupted)
        } else {
            None
        }
    }
}

impl Builds<'_> {
    /// Returns the streams of a build: empty standard input, and both
    /// output streams copied as whole lines to `output`. They are
    /// [`ExecIo::Copied`], so the build runs in a process group of its own,
    /// which phase ends on a cancel, at the deadline and when the build
    /// exits.
    fn copied_to(&self, output: &Arc<BuildOutput>) -> ExecIo {
        let output = Arc::clone(output);
        let deadline = self.deadline;
        let cancel = self.cancel.clone();
        ExecIo::copied(move |bytes| output.add(bytes.to_vec(), deadline, &cancel))
    }
}
