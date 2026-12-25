//! Waits until a started process is ready, and ends the wait when the process
//! ends, a deadline passes or the caller cancels.

use std::ffi::OsString;
use std::time::Duration;

use crate::clock::now;
use crate::engine::host::is_gone;
use crate::engine::keeper::AppEnd;
use crate::engine::probe::{self, Goal, HostExec, LogLines, Outcome};
use crate::engine::run::Op;
use crate::engine::run::launch::process_dir;
use crate::engine::run::start_process::Step;
use crate::engine::run::stop::Target;
use crate::engine::run::watch::{check, watch};
use crate::env::AppliedEnvironment;
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::run::Exit;
use crate::report::StartProblem;

/// How long `up` waits for a keeper's end line once it has seen the
/// keeper's app gone. The keeper writes the line as soon as it reaps the
/// app, so the wait is short. When the line has not come by then, the
/// report of the failed start holds no code and no signal.
pub(super) const END_LINE_WAIT: Duration = Duration::from_secs(2);

impl Op<'_, '_> {
    /// Waits until the started `target` is ready, as `process` says. When
    /// the process ends first, the failed start holds the code or signal
    /// that `end` reads from the keeper within [`END_LINE_WAIT`].
    pub(super) fn await_ready(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        target: &Target,
        environment: &dyn AppliedEnvironment,
        end: AppEnd,
        lines: Box<dyn LogLines + Send>,
    ) -> Step {
        let host = self.engine.host;
        let began = now();
        let own_deadline = began + process.ready_timeout;
        let deadline = own_deadline.min(self.deadlines.ready);
        let mut lines = lines;
        let mut ended = || {
            // A start that died before it recorded the app leaves only the
            // keeper, which ends when the app does.
            target
                .host
                .as_ref()
                .or(target.keeper.as_ref())
                .is_some_and(|app| host.identity(app).is_ok_and(is_gone))
        };
        let outcome = match &process.ready {
            None => {
                let grace_end = began + self.engine.settings.start_grace;
                match watch(grace_end.min(deadline), &mut ended, self.cancel) {
                    // The readiness deadline cut the watch short, so the
                    // process may still end within its start grace.
                    Outcome::Ready if self.deadlines.ready < grace_end => return Step::Uncertain,
                    outcome @ (Outcome::Ready
                    | Outcome::Failing { .. }
                    | Outcome::NotReady { .. }
                    | Outcome::Ended
                    | Outcome::Cancelled) => outcome,
                }
            }
            Some(probe) => {
                let inherited = &self.engine.settings.inherited;
                let exec = HostExec {
                    environment,
                    path: inherited
                        .get("PATH")
                        .map(OsString::from)
                        .unwrap_or_default(),
                    home: inherited
                        .get("HOME")
                        .map(OsString::from)
                        .unwrap_or_default(),
                    dir: process_dir(app, process),
                };
                let mut check = match check(app, process, &probe.check, &exec, &mut *lines) {
                    Ok(check) => check,
                    Err(error) => return Step::Errored(error),
                };
                probe::wait(
                    probe,
                    &mut check,
                    Goal::Ready,
                    deadline,
                    &mut ended,
                    self.cancel,
                )
            }
        };
        match outcome {
            Outcome::Ready => Step::Ready,
            Outcome::Cancelled => Step::Cancelled,
            Outcome::Ended => {
                let exit = end.wait(now() + END_LINE_WAIT, self.cancel);
                Step::Failed(StartProblem::exited(
                    exit.and_then(Exit::code),
                    exit.and_then(Exit::signal),
                ))
            }
            Outcome::NotReady { .. } | Outcome::Failing { .. } if own_deadline > deadline => {
                Step::Uncertain
            }
            Outcome::NotReady { waited, .. } => Step::Failed(StartProblem::not_ready(waited)),
            Outcome::Failing { .. } => Step::Failed(StartProblem::not_ready(now() - began)),
        }
    }
}
