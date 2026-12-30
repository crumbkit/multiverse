//! Stops a recorded process and its group, with its keeper: the order of the
//! looks, the signals and the waits.

use std::time::{Duration, Instant};

use rustix::process::Signal;

use super::{Identity, Processes, identify, signallable, vouched};
use crate::clock::now;
use crate::engine::host::{HostStop, HostStopped, HostStopping};
use crate::error::PhaseError;
use crate::record::run::HostProcess;

/// How far apart two looks at a process may lie for the later one to conclude
/// from the earlier one that a group without its leader is still phase's own.
///
/// Another process can take the group's id only after the last member of the
/// group has ended and the system has handed out the other process ids, of
/// which there are tens of thousands. That takes far longer than a second.
/// Looks are [`POLL_INTERVAL`](crate::clock::POLL_INTERVAL) apart, so a busy
/// machine still makes them in time, and a stop of containers between two
/// looks can take longer.
const LOOKS_APART: Duration = Duration::from_secs(1);

/// Begins the stop of the keeper and the app of `stop` through `processes`,
/// as [`HostStop`] describes, and sends the first signal. Each look at the
/// returned stop goes on with it and never waits.
///
/// The stop gives up its first wait at `deadline`. The app's grace and kill
/// wait count from the signal that the stop sends it, so an app whose keeper
/// ends late still has its whole grace, up to `deadline`. After `KILL`, the
/// stop waits the kill wait even when `deadline` has passed, so a caller
/// that keeps looking has the end by `deadline` plus the kill wait. A wait
/// that does not fit in an [`Instant`] ends at `deadline`.
///
/// A recorded pid or group of 0 or 1 makes the stop signal nothing and
/// report [`HostStopped::NotOurs`]. A group whose leader has gone counts as
/// ours only when [`vouched`] or [`settle`] proves it. Otherwise the stop
/// signals nothing and reports [`HostStopped::GroupUnverified`]. It reaps
/// each process when it is an ended child of this process, so a keeper
/// that this process started is not kept as a zombie.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read or a signal cannot be sent.
pub(crate) fn begin_stop<'a>(
    processes: &'a dyn Processes,
    stop: HostStop<'a>,
    deadline: Instant,
) -> Result<Box<dyn HostStopping + 'a>, PhaseError> {
    let over = |how| Ok(Box::new(Over(how)) as Box<dyn HostStopping>);
    if [stop.keeper, stop.app]
        .into_iter()
        .flatten()
        .any(|host| !signallable(host))
    {
        return over(HostStopped::NotOurs);
    }
    let looked = now();
    let keeper = look_at(processes, stop.keeper)?;
    let app = vouched(keeper, look_at(processes, stop.app)?);
    if keeper != Identity::Ours && app != Identity::Ours {
        return over(ended(&stop, keeper, app).unwrap_or(HostStopped::AlreadyGone));
    }
    if let (Some(host), Identity::Ours) = (stop.keeper, keeper) {
        processes.signal(host, Signal::TERM)?;
    }
    Ok(Box::new(Stopping {
        processes,
        stop,
        deadline,
        keeper,
        app,
        looked,
        app_signalled: false,
        wait: Wait::Asked(asked_until(&stop, deadline)),
    }))
}

/// A stop that was over as soon as it began.
struct Over(HostStopped);

impl HostStopping for Over {
    fn look(&mut self) -> Result<Option<HostStopped>, PhaseError> {
        Ok(Some(self.0))
    }
}

/// What a stop waits for, and until when.
#[derive(Clone, Copy)]
enum Wait {
    /// The keeper and the app were asked to stop.
    Asked(Instant),
    /// What was left of them was sent `KILL`.
    Killed(Instant),
}

/// A stop in progress.
struct Stopping<'a> {
    /// The process table.
    processes: &'a dyn Processes,
    /// What to stop, and how.
    stop: HostStop<'a>,
    /// When the first wait ends at the latest.
    deadline: Instant,
    /// What the keeper was at the last look.
    keeper: Identity,
    /// What the app was at the last look.
    app: Identity,
    /// When the last look began.
    looked: Instant,
    /// Whether the keeper was gone at a look, at which the stop signalled
    /// the app itself when there was one left.
    app_signalled: bool,
    /// What the stop waits for.
    wait: Wait,
}

impl HostStopping for Stopping<'_> {
    fn look(&mut self) -> Result<Option<HostStopped>, PhaseError> {
        loop {
            let before = std::mem::replace(&mut self.looked, now());
            let keeper = look_at(self.processes, self.stop.keeper)?;
            let app = look_at(self.processes, self.stop.app)?;
            let recent = now().duration_since(before) <= LOOKS_APART;
            self.keeper = settle(self.keeper, keeper, recent);
            self.app = settle(self.app, vouched(self.keeper, app), recent);
            if self.keeper != Identity::Ours && self.app != Identity::Ours {
                let how = ended(&self.stop, self.keeper, self.app);
                return Ok(Some(how.unwrap_or(HostStopped::Stopped)));
            }
            match self.wait {
                Wait::Asked(until) => {
                    let until = self.ask_app(until)?;
                    self.wait = Wait::Asked(until);
                    if now() < until {
                        return Ok(None);
                    }
                    self.kill()?;
                    self.wait = Wait::Killed(after(self.stop.kill_wait, self.deadline));
                }
                Wait::Killed(until) if now() < until => return Ok(None),
                Wait::Killed(_) => {
                    let left = if self.app == Identity::Ours {
                        self.stop.app
                    } else {
                        self.stop.keeper
                    };
                    return Ok(Some(HostStopped::Unstoppable {
                        group: left.map_or(0, |host| host.group),
                    }));
                }
            }
        }
    }
}

impl Stopping<'_> {
    /// Sends the app its stop signal once the keeper is gone, and returns
    /// when the wait that ends at `until` ends now. The app has its whole
    /// grace from its own signal, so a keeper that ended late does not
    /// shorten it.
    fn ask_app(&mut self, until: Instant) -> Result<Instant, PhaseError> {
        if self.keeper == Identity::Ours || self.app_signalled {
            return Ok(until);
        }
        self.app_signalled = true;
        let Some(host) = self.stop.app.filter(|_| self.app == Identity::Ours) else {
            return Ok(until);
        };
        self.processes.signal(host, self.stop.signal.signal())?;
        Ok(until.max(asked_until(&self.stop, self.deadline)))
    }

    /// Sends `KILL` to what is left of the keeper and the app.
    fn kill(&self) -> Result<(), PhaseError> {
        for (host, identity) in [(self.stop.keeper, self.keeper), (self.stop.app, self.app)] {
            if let (Some(host), Identity::Ours) = (host, identity) {
                self.processes.signal(host, Signal::KILL)?;
            }
        }
        Ok(())
    }
}

/// Returns what the recorded process `host` is now, after reaping it when it
/// is an ended child of this process. A missing one is gone.
fn look_at(processes: &dyn Processes, host: Option<&HostProcess>) -> Result<Identity, PhaseError> {
    match host {
        Some(host) => {
            processes.reap(host.pid);
            identify(processes, host)
        }
        None => Ok(Identity::Gone),
    }
}

/// Returns when the wait for a signal of `stop` that is sent now ends.
fn asked_until(stop: &HostStop<'_>, deadline: Instant) -> Instant {
    after(stop.grace.saturating_add(stop.kill_wait), deadline).min(deadline)
}

/// Returns the time `wait` from now, or `deadline` when that does not fit
/// in an [`Instant`], as for a wait of [`Duration::MAX`].
fn after(wait: Duration, deadline: Instant) -> Instant {
    now().checked_add(wait).unwrap_or(deadline)
}

/// Returns what a process that was `before` is now that it reads as
/// `after`. A process that phase stopped stays stopped, even when its pid
/// is reused meanwhile. A group that this stop found to be phase's own stays
/// its own after its leader ends when the look before was `recent`, as
/// [`LOOKS_APART`] says, because no stranger can have taken the id since.
/// After a longer time the group is not proven to be phase's own.
const fn settle(before: Identity, after: Identity, recent: bool) -> Identity {
    match (before, after) {
        (Identity::Gone | Identity::Reused, _) => before,
        (Identity::Ours, Identity::LeaderGone) if recent => Identity::Ours,
        _ => after,
    }
}

/// Returns how a stop ended once neither the keeper nor the app is ours,
/// or `None` when nothing of either is left. A group whose leader has gone
/// and that nothing proved ours is reported by its id, and phase never
/// signalled it.
fn ended(stop: &HostStop<'_>, keeper: Identity, app: Identity) -> Option<HostStopped> {
    for (host, identity) in [(stop.app, app), (stop.keeper, keeper)] {
        if let (Some(host), Identity::LeaderGone) = (host, identity) {
            return Some(HostStopped::GroupUnverified { group: host.group });
        }
    }
    (keeper == Identity::Unknown || app == Identity::Unknown).then_some(HostStopped::NotOurs)
}
