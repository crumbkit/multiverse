//! The end of the app: the waits for it to end by itself, and the stop of
//! its group by its stop signal, the grace and `KILL`.

use std::io::Write;
use std::process::ExitStatus;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Instant;

use rustix::process::Signal;

use super::{App, Event, Supervisor};
use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::keeper::KeeperExit;
use crate::engine::keeper::spec::write_end;
use crate::plan::restart::StopSignal;
use crate::record::process::{Processes, System};
use crate::record::run::{Ended, Exit};

impl Supervisor<'_> {
    /// Waits for the running app to end and returns its status, which is
    /// `None` when it could not be read, or returns `None` when a stop
    /// request comes first. The supervisor holds a sender, so the channel
    /// never closes, and a closed channel reads as a stop request.
    pub(super) fn app_ended(&self) -> Option<Option<ExitStatus>> {
        loop {
            match self.events.recv() {
                Ok(Event::Ended(status)) => return Some(status),
                Ok(Event::Recorded) => {}
                Ok(Event::Stop) | Err(_) => return None,
            }
        }
    }

    /// Stops the running `app` after a stop request, and writes how it
    /// ended to `end_output` when the end line is still owed.
    pub(super) fn stop(&self, app: &App, end_output: Option<impl Write>) -> KeeperExit {
        self.diagnostics
            .note("a stop request came, and the keeper stops the app");
        self.recorder.stopping(app.host.clone());
        let group = self.end_group(app, true);
        let ended = Ended::requested(group.status.and_then(Exit::of));
        if let Some(output) = end_output {
            write_end(output, ended);
        }
        if !group.gone {
            self.diagnostics
                .note("the app's group was still there after KILL");
            return KeeperExit::Unstoppable;
        }
        self.recorder.stopped(app.host.clone(), ended);
        KeeperExit::Stopped
    }

    /// Ends `app`'s group: it sends the stop signal and waits the grace,
    /// then sends `KILL` and waits the kill wait, and reports whether the
    /// group is gone and the status of a leader that ended meanwhile.
    /// `running` says whether the app's leader is still running. A group
    /// with no member left receives no signal.
    pub(super) fn end_group(&self, app: &App, running: bool) -> GroupEnd {
        let mut running = running;
        let mut status = None;
        let steps = [
            (
                StopSignal::signal(self.spec.stop.signal),
                self.spec.stop.grace,
            ),
            (Signal::KILL, self.spec.kill_wait),
        ];
        for (signal, wait) in steps {
            if !running && !System.group_exists(app.host.group) {
                return GroupEnd { gone: true, status };
            }
            let _ = System.signal(&app.host, signal);
            let deadline = now() + wait;
            if running && let Some(ended) = self.ended_by(deadline) {
                running = false;
                status = ended;
            }
            if !running && group_gone_by(app.host.group, deadline) {
                return GroupEnd { gone: true, status };
            }
        }
        GroupEnd {
            gone: false,
            status,
        }
    }

    /// Waits until the app ends, a stop request comes or `deadline`
    /// passes, and says which came first.
    pub(super) fn ended_within(&self, deadline: Instant) -> Within {
        loop {
            match self
                .events
                .recv_timeout(deadline.saturating_duration_since(now()))
            {
                Ok(Event::Ended(status)) => return Within::Ended(status),
                Ok(Event::Recorded) => {}
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return Within::Stop,
                Err(RecvTimeoutError::Timeout) => return Within::Running,
            }
        }
    }

    /// Waits until the app's end arrives or `deadline` passes, and returns
    /// the app's status, which is `None` when it could not be read, or
    /// returns `None` when the end did not arrive. A stop request
    /// meanwhile changes nothing.
    fn ended_by(&self, deadline: Instant) -> Option<Option<ExitStatus>> {
        loop {
            match self
                .events
                .recv_timeout(deadline.saturating_duration_since(now()))
            {
                Ok(Event::Ended(status)) => return Some(status),
                Ok(Event::Stop | Event::Recorded) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// What came first while the keeper waited out a restarted app's start
/// grace.
pub(super) enum Within {
    /// The app ended, with its status, which is `None` when it could not be
    /// read.
    Ended(Option<ExitStatus>),
    /// A stop request came.
    Stop,
    /// The grace passed and the app still runs.
    Running,
}

/// What ending an app's group found.
pub(super) struct GroupEnd {
    /// Whether the group is gone.
    pub(super) gone: bool,
    /// The status of the app's leader when it ended while the keeper ended
    /// the group, which is `None` when it could not be read or the leader
    /// had already ended.
    status: Option<ExitStatus>,
}

/// Polls until the group `group` has no member or `deadline` passes, and
/// reports whether it went. A group whose members phase did not start
/// gives no event when they end, so the keeper polls it (BASE-11).
fn group_gone_by(group: u32, deadline: Instant) -> bool {
    loop {
        if !System.group_exists(group) {
            return true;
        }
        if now() >= deadline {
            return false;
        }
        pause(POLL_INTERVAL);
    }
}
