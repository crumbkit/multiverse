//! Waits until a container that was started is ready.
//!
//! - An `http` probe asks the published port on 127.0.0.1.
//! - A `tcp` probe counts the published port as answering only when a
//!   connection stays open for 300 ms or the container sends data, because
//!   Docker's port proxy accepts a connection before anything in the
//!   container listens. The proxy can also hold a connection open after
//!   the container behind it has exited, so an answer makes the container
//!   ready only once a read of its state that began after the answer found
//!   it running. That read follows the answer at once. When it finds that
//!   the container has ended, the start fails as exited. A read that fails
//!   proves nothing, and the wait goes on until its deadline. The other
//!   probes need no such read, because an HTTP response, the exit status
//!   of a command and a log line come from inside the container.
//! - A `command` probe runs inside the container through `docker exec`.
//! - A `log` probe reads the container's output through `docker logs
//!   --timestamps`, at most once each [`LOG_INTERVAL`](crate::engine::container::runner::logs::LOG_INTERVAL), and each read asks
//!   only for the lines since the last line it handed over.
//! - A process without a probe is watched for the start grace, and a
//!   container that exits meanwhile fails to start. It is ready only once
//!   a read of its state that began after the grace found it running,
//!   because a slow Docker can answer a read after the grace with a state
//!   it took before the container exited. Only Docker's `running` status
//!   counts. When no such read comes before the process's ready timeout,
//!   which includes a Docker whose every read fails, the process fails as
//!   not ready, or the start is uncertain when the caller's deadline
//!   comes first.
//!
//! While it waits, phase reads the container's state at most once each
//! [`STATE_INTERVAL`](crate::engine::container::runner::watch::STATE_INTERVAL). A container that docker no longer has, that exited,
//! that Docker is restarting, or that Docker has restarted since it was
//! created has ended, so a container that crashes in a loop under its
//! restart policy fails to start. A process that does not become ready
//! within its ready timeout fails as not ready. When the caller's deadline
//! cuts the wait short first, the start is uncertain.
//!
//! `up` waits for several containers at once on one thread, so a wait is a
//! value that is looked at again and again. A look makes at most one attempt
//! of the probe and never pauses. The launch of another app can block `up`
//! for minutes, as when Docker pulls an image, and [`Waiting::put_off`]
//! leaves that time out of the ready timeout. The start grace goes on.

use std::time::{Duration, Instant};

use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::command::DockerExec;
use crate::engine::container::names::ContainerId;
use crate::engine::container::runner::logs::DockerLogs;
use crate::engine::container::runner::watch::Watcher;
use crate::engine::probe::{Check, Goal, LogWatch, Outcome, Wait};
use crate::engine::wait_notice::{Notices, Told};
use crate::name::{PortName, ProcessName};
use crate::plan::probe::{HttpStatus, LogPattern, Probe, ProbeCheck};
use crate::plan::{AppPlan, ProcessPlan};
use crate::report::StartProblem;

/// How the wait for one container ended.
pub(super) enum Readiness {
    /// The container is ready.
    Ready,
    /// The caller cancelled the wait.
    Cancelled,
    /// A deadline of the operation cut the wait short, so phase does not
    /// know whether the container would have become ready.
    Uncertain,
    /// The container failed to become ready.
    Failed(StartProblem),
}

/// What a wait waits for.
enum Awaited {
    /// The end of the start grace of a process without a readiness probe.
    Grace(Instant),
    /// Readiness, as the process's probe checks it.
    Probe(Box<Probing>),
}

/// What the attempts of a container's probe need from one look to the
/// next.
struct Probing {
    /// The attempts so far.
    attempts: Attempts,
    /// What runs a command probe in the container.
    exec: DockerExec,
    /// The reader of the container's output, for a log probe.
    lines: DockerLogs,
    /// The pattern of a log probe and whether a line has matched it, once
    /// the first look has compiled it.
    log: Option<LogWatch>,
}

/// A started container that `up` waits for.
pub(super) struct Waiting<'a> {
    /// The container's app.
    app: &'a AppPlan,
    /// The container's process.
    process: &'a ProcessPlan,
    /// When the caller's operation gives up.
    deadline: Instant,
    /// When the wait began, moved on by the time that `put_off` left out.
    began: Instant,
    /// The reads of the container's state.
    watcher: Watcher<'a>,
    /// What the wait waits for.
    awaited: Awaited,
    /// Whether the wait has given the host program's notice.
    told: Told,
}

impl<'a> Waiting<'a> {
    /// Begins to wait for the container `id`, which runs `process` of `app`
    /// and whose state `watcher` reads, until `deadline` at most. A process
    /// without a probe is watched for `grace`.
    pub(super) fn new(
        app: &'a AppPlan,
        process: &'a ProcessPlan,
        (id, watcher): (&ContainerId, Watcher<'a>),
        deadline: Instant,
        grace: Duration,
    ) -> Self {
        let began = now();
        let awaited = match &process.ready {
            None => Awaited::Grace(began + grace),
            Some(probe) => Awaited::Probe(Box::new(Probing {
                attempts: Attempts::new(probe),
                exec: DockerExec { id: id.clone() },
                lines: DockerLogs::new(id.clone()),
                log: None,
            })),
        };
        Self {
            app,
            process,
            deadline,
            began,
            watcher,
            awaited,
            told: Told::default(),
        }
    }

    /// Returns the name of the container's process.
    pub(super) const fn name(&self) -> &'a ProcessName {
        &self.process.name
    }

    /// Leaves `time`, in which `up` could not look at the container, out of
    /// its ready timeout. The start grace goes on, because the container runs
    /// meanwhile, and it is ready only once a read of its state that began
    /// after the grace found it running.
    pub(super) fn put_off(&mut self, time: Duration) {
        self.began += time;
    }

    /// Gives the notice of `notices` once this wait, which goes on, has taken
    /// long, and leaves the time that it took out of the ready timeout.
    pub(super) fn tell(&mut self, notices: Option<&Notices>) {
        let waited = now() - self.began;
        let told_for = self
            .told
            .tell(notices, waited, &self.app.name, self.process);
        self.put_off(told_for);
    }

    /// Looks once at the container, as the module docs say, and returns how
    /// its wait ended, or `None` while it goes on.
    pub(super) fn look(&mut self, cancel: &Cancel) -> Option<Readiness> {
        let own_deadline = self.began + self.process.ready_timeout;
        let deadline = own_deadline.min(self.deadline);
        let outcome = match (&mut self.awaited, &self.process.ready) {
            (Awaited::Probe(probing), Some(probe)) => {
                let Probing {
                    attempts,
                    exec,
                    lines,
                    log,
                } = &mut **probing;
                let read = (&*exec, lines, log);
                let Some(mut check) = check_of(self.app, self.process, probe, read) else {
                    return Some(Readiness::Failed(StartProblem::not_ready(Duration::ZERO)));
                };
                attempts.step(probe, &mut check, deadline, &self.watcher, cancel)?
            }
            // A wait that no read after the grace ends before the deadline
            // is not ready, and the match below makes it uncertain when the
            // operation's deadline came before the process's ready timeout.
            (Awaited::Grace(end), _) => {
                let watcher = &self.watcher;
                look_at_grace(
                    self.began,
                    (*end, deadline),
                    &mut || watcher.ended(),
                    &|| watcher.running_since(),
                    cancel,
                )?
            }
            (Awaited::Probe(_), None) => {
                return Some(Readiness::Failed(StartProblem::not_ready(Duration::ZERO)));
            }
        };
        Some(match outcome {
            Outcome::Ready => Readiness::Ready,
            Outcome::Cancelled => Readiness::Cancelled,
            Outcome::Ended => Readiness::Failed(StartProblem::exited(self.watcher.code(), None)),
            // The ready deadline of the operation, which comes before the
            // process's own ready timeout, cut the wait short.
            Outcome::NotReady { .. } | Outcome::Failing { .. } if own_deadline > deadline => {
                Readiness::Uncertain
            }
            Outcome::NotReady { .. } | Outcome::Failing { .. } => {
                Readiness::Failed(StartProblem::not_ready(now() - self.began))
            }
        })
    }
}

/// Returns the check of `probe` against the container of `process` of
/// `app`, or `None` when no attempt could pass, because the probe names a
/// port that the app lacks or a pattern that is no regular expression.
/// `log` keeps the watch of a log probe from one look to the next.
fn check_of<'a>(
    app: &AppPlan,
    process: &ProcessPlan,
    probe: &'a Probe,
    (exec, lines, log): (&'a DockerExec, &'a mut DockerLogs, &'a mut Option<LogWatch>),
) -> Option<Check<'a>> {
    let port = |name: Option<&PortName>| {
        name.and_then(|name| app.ports.get(name))
            .map(|port| port.get())
    };
    Some(match &probe.check {
        ProbeCheck::Http { path, status, json } => Check::Http {
            port: port(process.port.as_ref())?,
            path,
            status: status.map(HttpStatus::get),
            json,
        },
        ProbeCheck::Tcp { port: name } => Check::Published {
            port: port(Some(name))?,
        },
        ProbeCheck::Command { run } => Check::Command { run, exec },
        ProbeCheck::Log { pattern } => {
            let watch = match log.take() {
                Some(watch) => watch,
                None => LogWatch::new(LogPattern::new(pattern).ok()?),
            };
            Check::Log {
                watch: log.insert(watch),
                lines,
            }
        }
    })
}

/// The attempts of a container's probe under the probe's thresholds.
/// Docker's port proxy can hold a connection open after the container behind
/// it has exited, so a pass of [`Check::Published`] makes the container
/// ready only once a read of its state that began after the pass found it
/// running, as [`look_at_grace`] decides with the pass as the end of the
/// grace. The first such read follows the pass at once.
pub(super) struct Attempts {
    /// The attempts so far.
    wait: Wait,
    /// When the attempts began.
    began: Instant,
    /// When the published port answered, once it has.
    answered: Option<Instant>,
}

impl Attempts {
    /// Begins the attempts of `probe`, the first of which is due at once.
    pub(super) fn new(probe: &Probe) -> Self {
        Self {
            wait: Wait::new(probe, Goal::Ready),
            began: now(),
            answered: None,
        }
    }

    /// Makes the attempt of `check` that is due, if any, and returns how the
    /// wait ended, or `None` while it goes on.
    pub(super) fn step(
        &mut self,
        probe: &Probe,
        check: &mut Check<'_>,
        deadline: Instant,
        watcher: &Watcher<'_>,
        cancel: &Cancel,
    ) -> Option<Outcome> {
        let mut ended = || watcher.ended();
        let answered = match self.answered {
            Some(answered) => answered,
            None => {
                let outcome = self.wait.step(probe, check, deadline, &mut ended, cancel)?;
                if outcome != Outcome::Ready || !matches!(check, Check::Published { .. }) {
                    return Some(outcome);
                }
                watcher.read_next();
                *self.answered.insert(now())
            }
        };
        let running_since = || watcher.running_since();
        look_at_grace(
            self.began,
            (answered, deadline),
            &mut ended,
            &running_since,
            cancel,
        )
    }
}

/// Looks once at a container that has to run until `grace_end`, in a wait
/// that began at `began`, and returns how the wait ended, or `None` while it
/// goes on. The container is ready once a read of its state that began at
/// or after `grace_end` found it running, as `running_since` tells. A read
/// that a slow Docker answers late can report a container running that has
/// since exited, so the wall clock passing `grace_end` proves nothing by
/// itself. The wait ends early when `ended` reports the container ended or
/// `cancel` is set, and an end that `ended` reports wins over a read that
/// found the container running. It ends as [`Outcome::NotReady`] once
/// `deadline` passes with no such read, which is also how it ends when every
/// read of a Docker that keeps failing fails.
pub(super) fn look_at_grace(
    began: Instant,
    (grace_end, deadline): (Instant, Instant),
    ended: &mut dyn FnMut() -> bool,
    running_since: &dyn Fn() -> Option<Instant>,
    cancel: &Cancel,
) -> Option<Outcome> {
    if cancel.is_cancelled() {
        return Some(Outcome::Cancelled);
    }
    if ended() {
        return Some(Outcome::Ended);
    }
    if running_since().is_some_and(|since| since >= grace_end) {
        return Some(Outcome::Ready);
    }
    let at = now();
    (at >= deadline).then(|| Outcome::NotReady {
        waited: at - began,
        last: None,
    })
}

#[cfg(test)]
#[path = "tests/ready.rs"]
mod tests;
