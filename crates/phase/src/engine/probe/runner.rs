//! The runner, which attempts a [`Check`] at an interval and counts
//! consecutive passes and failures against the probe's thresholds.
//! [`Tally`] holds the count and decides without a clock, [`Wait`] makes an
//! attempt when one is due, and [`wait`] paces the attempts through
//! [`crate::clock`].

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use super::{Attempt, Check, Failure};
use crate::cancel::Cancel;
use crate::clock::now;
#[cfg(test)]
use crate::clock::{POLL_INTERVAL, pause};
use crate::plan::probe::Probe;

/// The longest time between two attempts of a readiness wait. mxv polled a
/// starting process every 20 ms, and an interval this short keeps `up` from
/// waiting a whole period of 10 s for a process that is already ready.
pub(crate) const READY_INTERVAL: Duration = Duration::from_millis(100);

/// The consecutive passes and failures of a probe's attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tally {
    /// The passes in a row that make the process ready.
    success_threshold: NonZeroU32,
    /// The failures in a row that make the probe fail.
    failure_threshold: NonZeroU32,
    /// The passes in a row so far.
    passes: u32,
    /// The failures in a row so far.
    failures: u32,
}

/// What a [`Tally`] concludes after an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The passes in a row have reached the success threshold.
    Passing,
    /// The failures in a row have reached the failure threshold.
    Failing,
    /// Neither threshold is reached.
    Undecided,
}

impl Tally {
    /// Returns a tally of no attempts under `probe`'s thresholds.
    pub(crate) const fn new(probe: &Probe) -> Self {
        Self {
            success_threshold: probe.success_threshold,
            failure_threshold: probe.failure_threshold,
            passes: 0,
            failures: 0,
        }
    }

    /// Counts one attempt that `passed` or not, and returns the verdict. A
    /// pass ends a run of failures, and a failure ends a run of passes.
    pub(crate) fn record(&mut self, passed: bool) -> Verdict {
        if passed {
            self.failures = 0;
            self.passes = self.passes.saturating_add(1);
            if self.passes >= self.success_threshold.get() {
                return Verdict::Passing;
            }
        } else {
            self.passes = 0;
            self.failures = self.failures.saturating_add(1);
            if self.failures >= self.failure_threshold.get() {
                return Verdict::Failing;
            }
        }
        Verdict::Undecided
    }
}

/// What a [`wait`] waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Goal {
    /// Readiness, during `up`. The wait attempts the check every
    /// [`READY_INTERVAL`], or every period when that is shorter, and ends
    /// when the passes in a row reach the success threshold. Failures never
    /// end it, because a process may take until its ready timeout to start
    /// listening.
    Ready,
    /// Liveness, in a keeper. The wait attempts the check once each period,
    /// and ends when the failures in a row reach the failure threshold.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "a keeper waits for liveness when liveness probes land"
        )
    )]
    Failing,
}

/// How a [`wait`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The goal [`Goal::Ready`] was reached.
    Ready,
    /// The goal [`Goal::Failing`] was reached, and `last` is the reason
    /// that the last attempt failed.
    Failing {
        /// Why the last attempt failed.
        last: Failure,
    },
    /// The deadline passed before the goal was reached. `waited` is the
    /// time since the wait began, and `last` is the reason that the last
    /// attempt failed, or `None` when it passed or none was made.
    NotReady {
        /// How long the wait lasted.
        waited: Duration,
        /// Why the last attempt failed.
        last: Option<Failure>,
    },
    /// The process ended during the wait.
    Ended,
    /// The caller cancelled the wait.
    Cancelled,
}

/// A wait in progress, which makes the attempts of a check that its caller
/// asks for one [`Wait::step`] at a time.
#[derive(Debug)]
pub(crate) struct Wait {
    /// What the wait waits for.
    goal: Goal,
    /// The time from the start of one attempt to the start of the next.
    interval: Duration,
    /// When the wait began.
    began: Instant,
    /// When the next attempt is due.
    next: Instant,
    /// The passes and failures so far.
    tally: Tally,
    /// Why the last attempt failed, or `None` when it passed or none was
    /// made.
    last: Option<Failure>,
}

impl Wait {
    /// Begins a wait for `goal` under the thresholds of `probe`, whose first
    /// attempt is due at once.
    pub(crate) fn new(probe: &Probe, goal: Goal) -> Self {
        let began = now();
        Self {
            goal,
            interval: match goal {
                Goal::Ready => READY_INTERVAL.min(probe.period),
                Goal::Failing => probe.period,
            },
            began,
            next: began,
            tally: Tally::new(probe),
            last: None,
        }
    }

    /// Looks once at `check`, and returns how the wait ended, or `None`
    /// while it goes on. It makes the attempt that is due, if any, and never
    /// pauses. No attempt outlasts the timeout of `probe` or the deadline.
    ///
    /// While the wait waits for readiness, each step lets a log check read
    /// its new lines, and looks for a match before and after it sees that
    /// the process ended. A log line that matches is attempted at once, even
    /// when the deadline has just passed, so a process that writes its ready
    /// line and then exits counts as ready.
    pub(crate) fn step(
        &mut self,
        probe: &Probe,
        check: &mut Check<'_>,
        deadline: Instant,
        ended: &mut dyn FnMut() -> bool,
        cancel: &Cancel,
    ) -> Option<Outcome> {
        if cancel.is_cancelled() {
            return Some(Outcome::Cancelled);
        }
        let ready = self.goal == Goal::Ready;
        let mut matched = ready && check.poll();
        if !matched && ended() {
            // The process may have written its line since the first look.
            matched = ready && check.poll();
            if !matched {
                return Some(Outcome::Ended);
            }
        }
        let started = now();
        let left = deadline.saturating_duration_since(started);
        if left.is_zero() && !matched {
            return Some(Outcome::NotReady {
                waited: started.saturating_duration_since(self.began),
                last: self.last.clone(),
            });
        }
        if started < self.next && !matched {
            return None;
        }
        let attempt = check.attempt(probe.timeout.min(left), cancel);
        if cancel.is_cancelled() {
            return Some(Outcome::Cancelled);
        }
        let passed = attempt == Attempt::Passed;
        self.last = match attempt {
            Attempt::Passed => None,
            Attempt::Failed(failure) => Some(failure),
        };
        match (self.tally.record(passed), self.goal, self.last.clone()) {
            (Verdict::Passing, Goal::Ready, _) => return Some(Outcome::Ready),
            (Verdict::Failing, Goal::Failing, Some(failure)) => {
                return Some(Outcome::Failing { last: failure });
            }
            _ => {}
        }
        self.next = if matched {
            started
        } else {
            (started + self.interval).min(deadline)
        };
        None
    }
}

/// Attempts `check` until `goal` is reached, `deadline` passes, `ended`
/// reports that the process has ended, or `cancel` is set. The first
/// attempt starts at once, and later attempts follow at the goal's
/// interval. Between attempts it takes a [`Wait::step`] every
/// [`POLL_INTERVAL`].
#[cfg(test)]
pub(crate) fn wait(
    probe: &Probe,
    check: &mut Check<'_>,
    goal: Goal,
    deadline: Instant,
    ended: &mut dyn FnMut() -> bool,
    cancel: &Cancel,
) -> Outcome {
    let mut wait = Wait::new(probe, goal);
    loop {
        if let Some(outcome) = wait.step(probe, check, deadline, ended, cancel) {
            return outcome;
        }
        let remaining = wait.next.saturating_duration_since(now());
        if !remaining.is_zero() {
            pause(POLL_INTERVAL.min(remaining));
        }
    }
}
