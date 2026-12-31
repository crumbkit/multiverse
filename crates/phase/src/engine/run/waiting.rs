//! A started host process that `up` waits for, and one look at it.
//!
//! `up` waits for several processes at once on one thread, so a wait is a
//! value that the loop looks at again and again. A look makes at most one
//! attempt of the readiness probe and never pauses, but an attempt can take
//! the probe's timeout, and a process that ended is given
//! [`END_LINE_WAIT`] for its keeper's end line.
//!
//! The ready timeout of a process counts the time in which `up` could look
//! at it. The start of another app can block `up` for minutes, as when
//! Docker pulls an image, and [`Waiting::put_off`] leaves that time out.

use std::ffi::OsString;
use std::time::{Duration, Instant};

use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::host::is_gone;
use crate::engine::keeper::AppEnd;
use crate::engine::probe::{FollowedLog, Goal, HostExec, LogWatch, Outcome, Wait};
use crate::engine::run::Op;
use crate::engine::run::launch::process_dir;
use crate::engine::run::start_process::Step;
use crate::engine::run::stop::Target;
use crate::engine::run::watch::{check, watch};
use crate::engine::wait_notice::Told;
use crate::env::AppliedEnvironment;
use crate::plan::{AppPlan, ProcessKind, ProcessPlan};
use crate::record::run::Exit;
use crate::report::{Note, StartProblem};

/// How long `up` waits for a keeper's end line once it has seen the
/// keeper's app gone. The keeper writes the line as soon as it reaps the
/// app, so the wait is short. When the line has not come by then, the
/// report of the failed start holds no code and no signal.
const END_LINE_WAIT: Duration = Duration::from_secs(2);

/// What a wait waits for.
enum Awaited {
    /// The exit of a oneshot.
    Exit,
    /// The end of the start grace of a process without a readiness probe.
    Grace(Instant),
    /// Readiness, as the process's probe checks it.
    Probe {
        /// The attempts so far.
        wait: Wait,
        /// The pattern of a log probe and whether a line has matched it,
        /// once the first look has compiled it.
        log: Option<LogWatch>,
    },
}

/// A started process that `up` waits for.
pub(super) struct Waiting<'p> {
    /// The process's app.
    pub(super) app: &'p AppPlan,
    /// The process.
    pub(super) process: &'p ProcessPlan,
    /// The keeper and the process that run.
    pub(super) target: Target,
    /// The note of the running process that this one replaced, if any.
    pub(super) replaces: Option<Note>,
    /// The environment, which a command probe gets.
    environment: Box<dyn AppliedEnvironment>,
    /// The follower of the process's log.
    lines: FollowedLog,
    /// The reader of how the process ended.
    end: AppEnd,
    /// When the wait began, moved on by the time that `put_off` left out.
    began: Instant,
    /// What the wait waits for.
    awaited: Awaited,
    /// Whether the wait has given the host program's notice.
    told: Told,
}

impl<'p> Waiting<'p> {
    /// Begins to wait for the running `target`, the `process` of `app`. A
    /// process without a probe is watched for `grace`.
    pub(super) fn new(
        app: &'p AppPlan,
        process: &'p ProcessPlan,
        target: Target,
        environment: Box<dyn AppliedEnvironment>,
        (end, lines): (AppEnd, FollowedLog),
        grace: Duration,
    ) -> Self {
        let began = now();
        let awaited = match (&process.kind, &process.ready) {
            (ProcessKind::Oneshot { .. }, _) => Awaited::Exit,
            (ProcessKind::LongRunning, None) => Awaited::Grace(began + grace),
            (ProcessKind::LongRunning, Some(probe)) => Awaited::Probe {
                wait: Wait::new(probe, Goal::Ready),
                log: None,
            },
        };
        Self {
            app,
            process,
            target,
            replaces: None,
            environment,
            lines,
            end,
            began,
            awaited,
            told: Told::default(),
        }
    }

    /// Leaves `time`, in which `up` could not look at the process, out of
    /// its ready timeout.
    pub(super) fn put_off(&mut self, time: Duration) {
        self.began += time;
    }
}

impl Op<'_, '_> {
    /// Looks at `waiting` until its wait ends, and returns the step that
    /// ended it.
    pub(super) fn wait_for(&self, waiting: &mut Waiting<'_>) -> Step {
        loop {
            if let Some(step) = self.look(waiting) {
                return step;
            }
            pause(POLL_INTERVAL);
        }
    }

    /// Looks once at `waiting`, and returns the step that ends its wait, or
    /// `None` while it goes on. A wait that goes on and has taken long gives
    /// the host program's notice, and leaves the time that it took out of the
    /// ready timeout.
    pub(super) fn look(&self, waiting: &mut Waiting<'_>) -> Option<Step> {
        let step = self.ended(waiting);
        if step.is_none() {
            let waited = now() - waiting.began;
            let told_for = waiting.told.tell(
                self.engine.settings.wait_notice,
                waited,
                &waiting.app.name,
                waiting.process,
            );
            waiting.put_off(told_for);
        }
        step
    }

    /// Returns the step that ends the wait for `waiting`, as one look at it
    /// finds, or `None` while it goes on.
    ///
    /// The process has its ready timeout, and no longer than the caller's
    /// readiness deadline. When it ends first, the failed start holds the
    /// code or signal that its keeper reports within [`END_LINE_WAIT`]. A
    /// oneshot that exits with status 0 completes instead. No failure holds
    /// anything that the process wrote.
    fn ended(&self, waiting: &mut Waiting<'_>) -> Option<Step> {
        let host = self.engine.host;
        let own_deadline = waiting.began + waiting.process.ready_timeout;
        let deadline = own_deadline.min(self.deadlines.ready);
        let target = &waiting.target;
        let mut ended = || {
            // A start that died before it recorded the app leaves only the
            // keeper, which ends when the app does.
            target
                .host
                .as_ref()
                .or(target.keeper.as_ref())
                .is_some_and(|app| host.identity(app).is_ok_and(is_gone))
        };
        let outcome = match &mut waiting.awaited {
            Awaited::Exit => {
                let seen = watch(deadline, &mut ended, self.cancel)?;
                // `watch` returns ready when its deadline passes first.
                if seen == Outcome::Ready {
                    Outcome::NotReady {
                        waited: now() - waiting.began,
                        last: None,
                    }
                } else {
                    seen
                }
            }
            Awaited::Grace(grace_end) => {
                let seen = watch((*grace_end).min(deadline), &mut ended, self.cancel)?;
                // When the readiness deadline cut the watch short, the
                // process may still end within its start grace.
                if seen == Outcome::Ready && self.deadlines.ready < *grace_end {
                    return Some(Step::Uncertain);
                }
                seen
            }
            Awaited::Probe { wait, log } => {
                let probe = waiting.process.ready.as_ref()?;
                let inherited = &self.engine.settings.inherited;
                let value = |name| inherited.get(name).map(OsString::from).unwrap_or_default();
                let exec = HostExec {
                    environment: waiting.environment.as_ref(),
                    path: value("PATH"),
                    home: value("HOME"),
                    dir: process_dir(waiting.app, waiting.process),
                };
                let check = check(
                    waiting.app,
                    waiting.process,
                    &probe.check,
                    &exec,
                    log,
                    &mut *waiting.lines,
                );
                match check {
                    Ok(mut check) => {
                        wait.step(probe, &mut check, deadline, &mut ended, self.cancel)?
                    }
                    Err(error) => return Some(Step::Errored(error)),
                }
            }
        };
        Some(match outcome {
            Outcome::Ready => Step::Ready,
            Outcome::Cancelled => Step::Cancelled,
            Outcome::Ended => {
                let exit =
                    std::mem::take(&mut waiting.end).wait(now() + END_LINE_WAIT, self.cancel);
                if matches!(waiting.awaited, Awaited::Exit) && exit == Some(Exit::Code(0)) {
                    Step::Completed
                } else {
                    Step::Failed(StartProblem::exited(
                        exit.and_then(Exit::code),
                        exit.and_then(Exit::signal),
                    ))
                }
            }
            Outcome::NotReady { .. } | Outcome::Failing { .. } if own_deadline > deadline => {
                Step::Uncertain
            }
            Outcome::NotReady { .. } | Outcome::Failing { .. } => {
                Step::Failed(StartProblem::not_ready(now() - waiting.began))
            }
        })
    }
}
