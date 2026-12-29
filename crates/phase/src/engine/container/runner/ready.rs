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
//! While it waits, `start` reads the container's state at most once each
//! [`STATE_INTERVAL`](crate::engine::container::runner::watch::STATE_INTERVAL). A container that docker no longer has, that exited,
//! that Docker is restarting, or that Docker has restarted since it was
//! created has ended, so a container that crashes in a loop under its
//! restart policy fails to start. A process that does not become ready
//! within its ready timeout fails as not ready. When the caller's deadline
//! cuts the wait short first, the start is uncertain.

use std::time::{Duration, Instant};

use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::container::command::DockerExec;
use crate::engine::container::objects::Inspected;
use crate::engine::container::runner::ComposeRunner;
use crate::engine::container::runner::logs::DockerLogs;
use crate::engine::container::runner::watch::{Watcher, read_state};
use crate::engine::containers::ContainerStart;
use crate::engine::probe::{self, Check, Goal, LogWatch, Outcome};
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

impl ComposeRunner {
    /// Waits until the container `inspected` of `process` is ready, as the
    /// module docs say.
    pub(super) fn ready(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        inspected: &Inspected,
        start: &ContainerStart<'_>,
    ) -> Readiness {
        let began = now();
        let own_deadline = began + process.ready_timeout;
        let deadline = own_deadline.min(start.deadline);
        let id = inspected.container.id().clone();
        let read = || read_state(&inspected.container);
        let watcher = Watcher::new(&read);
        let outcome = match &process.ready {
            // A wait that no read after the grace ends before the deadline
            // is not ready, and the match below makes it uncertain when the
            // operation's deadline came before the process's ready timeout.
            None => watch_grace(
                began + self.start_grace,
                deadline,
                &mut || watcher.ended(),
                &|| watcher.running_since(),
                start.cancel,
            ),
            Some(probe) => {
                let exec = DockerExec { id: id.clone() };
                let mut logs = DockerLogs::new(id.clone());
                let mut log = None;
                let port = |port: Option<&crate::name::PortName>| {
                    port.and_then(|port| app.ports.get(port))
                        .map(|port| port.get())
                };
                let mut check = match &probe.check {
                    ProbeCheck::Http { path, status, json } => match port(process.port.as_ref()) {
                        Some(port) => Check::Http {
                            port,
                            path,
                            status: status.map(HttpStatus::get),
                            json,
                        },
                        None => return Readiness::Failed(StartProblem::not_ready(Duration::ZERO)),
                    },
                    ProbeCheck::Tcp { port: name } => match port(Some(name)) {
                        Some(port) => Check::Published { port },
                        None => return Readiness::Failed(StartProblem::not_ready(Duration::ZERO)),
                    },
                    ProbeCheck::Command { run } => Check::Command { run, exec: &exec },
                    ProbeCheck::Log { pattern } => match LogPattern::new(pattern) {
                        Ok(pattern) => Check::Log {
                            watch: log.insert(LogWatch::new(pattern)),
                            lines: &mut logs,
                        },
                        Err(_) => {
                            return Readiness::Failed(StartProblem::not_ready(Duration::ZERO));
                        }
                    },
                };
                wait_for(probe, &mut check, deadline, &watcher, start.cancel)
            }
        };
        match outcome {
            Outcome::Ready => Readiness::Ready,
            Outcome::Cancelled => Readiness::Cancelled,
            Outcome::Ended => Readiness::Failed(StartProblem::exited(watcher.code(), None)),
            // The ready deadline of the operation, which comes before the
            // process's own ready timeout, cut the wait short.
            Outcome::NotReady { .. } | Outcome::Failing { .. } if own_deadline > deadline => {
                Readiness::Uncertain
            }
            Outcome::NotReady { waited, .. } => Readiness::Failed(StartProblem::not_ready(waited)),
            Outcome::Failing { .. } => Readiness::Failed(StartProblem::not_ready(now() - began)),
        }
    }
}

/// Waits until `check` passes under `probe`'s thresholds, as
/// [`probe::wait`] does. Docker's port proxy can hold a connection open
/// after the container behind it has exited, so a pass of
/// [`Check::Published`] makes the container ready only once a read of its
/// state that began after the pass found it running, as [`watch_grace`]
/// decides with the pass as the end of the grace. The first such read
/// follows the pass at once.
pub(super) fn wait_for(
    probe: &Probe,
    check: &mut Check<'_>,
    deadline: Instant,
    watcher: &Watcher<'_>,
    cancel: &Cancel,
) -> Outcome {
    let began = now();
    let mut ended = || watcher.ended();
    let outcome = probe::wait(probe, check, Goal::Ready, deadline, &mut ended, cancel);
    if outcome != Outcome::Ready || !matches!(check, Check::Published { .. }) {
        return outcome;
    }
    watcher.read_next();
    let running_since = || watcher.running_since();
    let mut settled = watch_grace(now(), deadline, &mut ended, &running_since, cancel);
    // The time waited counts from the start of the whole wait.
    if let Outcome::NotReady { waited, .. } = &mut settled {
        *waited = now() - began;
    }
    settled
}

/// Watches a container without a probe through its start grace, which
/// ends at `grace_end`. The container is ready once a read of its state
/// that began at or after `grace_end` found it running, as
/// `running_since` tells. A read that a slow Docker answers late can
/// report a container running that has since exited, so the wall clock
/// passing `grace_end` proves nothing by itself. The watch ends early when
/// `ended` reports the container ended or `cancel` is set, and an end
/// that `ended` reports wins over a read that found the container running.
/// It returns [`Outcome::NotReady`] once `deadline` passes with no such
/// read, which is also how it ends when every read of a Docker that keeps
/// failing fails.
pub(crate) fn watch_grace(
    grace_end: Instant,
    deadline: Instant,
    ended: &mut dyn FnMut() -> bool,
    running_since: &dyn Fn() -> Option<Instant>,
    cancel: &Cancel,
) -> Outcome {
    let began = now();
    loop {
        if cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        if ended() {
            return Outcome::Ended;
        }
        if running_since().is_some_and(|since| since >= grace_end) {
            return Outcome::Ready;
        }
        let at = now();
        if at >= deadline {
            return Outcome::NotReady {
                waited: at - began,
                last: None,
            };
        }
        pause(POLL_INTERVAL.min(deadline - at));
    }
}
