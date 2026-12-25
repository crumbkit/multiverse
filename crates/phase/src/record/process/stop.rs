//! Stops a recorded process and its group, with its keeper: the order of the
//! looks, the signals and the waits.

use std::time::{Duration, Instant};

use rustix::process::Signal;

use super::{Identity, Processes, identify, signallable, vouched};
use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::host::{HostStop, HostStopped};
use crate::error::PhaseError;
use crate::record::run::HostProcess;

/// Stops the keeper and the app of `stop` through `processes`, as
/// [`HostStop`] describes, and gives up the first wait at `deadline`. The
/// app's grace and kill wait count from the signal that `stop_host` sends
/// it, so an app whose keeper ends late still has its whole grace, up to
/// `deadline`. After `KILL`, it waits the kill wait even when `deadline` has
/// passed, so it returns by `deadline` plus the kill wait. A wait that does
/// not fit in an [`Instant`] ends at `deadline`.
///
/// A recorded pid or group of 0 or 1 makes it signal nothing and report
/// [`HostStopped::NotOurs`]. A group whose leader has gone counts as ours
/// only when [`vouched`] or [`settle`] proves it. Otherwise `stop_host`
/// signals nothing and reports [`HostStopped::GroupUnverified`]. It reaps
/// each process when it is an ended child of this process, so a keeper
/// that this process started is not kept as a zombie.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read or a signal cannot be sent.
pub(crate) fn stop_host(
    processes: &dyn Processes,
    stop: &HostStop<'_>,
    deadline: Instant,
) -> Result<HostStopped, PhaseError> {
    let look = |host: Option<&HostProcess>| -> Result<Identity, PhaseError> {
        match host {
            Some(host) => {
                processes.reap(host.pid);
                identify(processes, host)
            }
            None => Ok(Identity::Gone),
        }
    };
    if [stop.keeper, stop.app]
        .into_iter()
        .flatten()
        .any(|host| !signallable(host))
    {
        return Ok(HostStopped::NotOurs);
    }
    let keeper = look(stop.keeper)?;
    let app = vouched(keeper, look(stop.app)?);
    if keeper != Identity::Ours && app != Identity::Ours {
        return Ok(ended(stop, keeper, app).unwrap_or(HostStopped::AlreadyGone));
    }
    let signal = stop.signal.signal();
    let mut app_signalled = false;
    if let (Some(host), Identity::Ours) = (stop.keeper, keeper) {
        processes.signal(host, Signal::TERM)?;
    }
    let mut first = after(stop.grace.saturating_add(stop.kill_wait), deadline).min(deadline);
    let (mut keeper, mut app) = (keeper, app);
    loop {
        keeper = settle(keeper, look(stop.keeper)?);
        app = settle(app, vouched(keeper, look(stop.app)?));
        if keeper != Identity::Ours && app != Identity::Ours {
            return Ok(ended(stop, keeper, app).unwrap_or(HostStopped::Stopped));
        }
        if keeper != Identity::Ours && !app_signalled {
            if let Some(host) = stop.app.filter(|_| app == Identity::Ours) {
                processes.signal(host, signal)?;
                // The app has its whole grace from its own signal, so a
                // keeper that ended late does not shorten it.
                first = first
                    .max(after(stop.grace.saturating_add(stop.kill_wait), deadline).min(deadline));
            }
            app_signalled = true;
        }
        if now() >= first {
            break;
        }
        pause(POLL_INTERVAL);
    }
    for (host, identity) in [(stop.keeper, keeper), (stop.app, app)] {
        if let (Some(host), Identity::Ours) = (host, identity) {
            processes.signal(host, Signal::KILL)?;
        }
    }
    let last = after(stop.kill_wait, deadline);
    loop {
        keeper = settle(keeper, look(stop.keeper)?);
        app = settle(app, vouched(keeper, look(stop.app)?));
        if keeper != Identity::Ours && app != Identity::Ours {
            return Ok(ended(stop, keeper, app).unwrap_or(HostStopped::Stopped));
        }
        if now() >= last {
            let left = if app == Identity::Ours {
                stop.app
            } else {
                stop.keeper
            };
            return Ok(HostStopped::Unstoppable {
                group: left.map_or(0, |host| host.group),
            });
        }
        pause(POLL_INTERVAL);
    }
}

/// Returns the time `wait` from now, or `deadline` when that does not fit
/// in an [`Instant`], as for a wait of [`Duration::MAX`].
fn after(wait: Duration, deadline: Instant) -> Instant {
    now().checked_add(wait).unwrap_or(deadline)
}

/// Returns what a process that was `before` is now that it reads as
/// `after`. A process that phase stopped stays stopped, even when its pid
/// is reused meanwhile. A group whose leader this stop found to be phase's
/// own stays its own after the leader ends, because a group keeps its id
/// while it has a member, so no stranger can take the id meanwhile.
const fn settle(before: Identity, after: Identity) -> Identity {
    match (before, after) {
        (Identity::Gone | Identity::Reused, _) => before,
        (Identity::Ours, Identity::LeaderGone) => Identity::Ours,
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
