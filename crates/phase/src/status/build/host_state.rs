//! Telling the state of a host process from its record entries and the
//! process table.

use crate::engine::restart::{AfterExit, after_exit};
use crate::error::PhaseError;
use crate::plan::restart::Restart;
use crate::record::process::{self, Identity, Processes, vouched};
use crate::record::run::{Ended, EntryState, Exit, HostEntry};
use crate::status::{ProcessState, UnknownReason};

/// Returns what a host process is doing, from its keeper and own entries
/// and what the process table shows of each live one. A stopped entry was
/// checked as gone when it was recorded, so only live entries are looked
/// up.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the table cannot be read.
pub(crate) fn host_state(
    keeper: Option<&HostEntry>,
    entry: Option<&HostEntry>,
    processes: &dyn Processes,
) -> Result<ProcessState, PhaseError> {
    let mut identities = [Identity::Gone, Identity::Gone];
    for (identity, named) in identities.iter_mut().zip([keeper, entry]) {
        let Some(host) = named
            .filter(|named| named.live())
            .and_then(|named| named.host.as_ref())
        else {
            continue;
        };
        if !process::signallable(host) {
            return Ok(ProcessState::unknown(UnknownReason::Unsignallable));
        }
        *identity = process::identify(processes, host)?;
    }
    identities[1] = vouched(identities[0], identities[1]);
    if identities.contains(&Identity::Unknown) {
        return Ok(ProcessState::unknown(UnknownReason::Unreadable));
    }
    if identities.contains(&Identity::LeaderGone) {
        return Ok(ProcessState::unknown(UnknownReason::LeaderGone));
    }
    let [keeper_ours, process_ours] = identities.map(|identity| identity == Identity::Ours);
    let stopping = [keeper, entry]
        .into_iter()
        .flatten()
        .any(|named| named.state == EntryState::Stopping);
    Ok(if stopping && (keeper_ours || process_ours) {
        ProcessState::Stopping
    } else if process_ours {
        ProcessState::Running
    } else if keeper_ours {
        let started =
            entry.is_some_and(|entry| entry.host.is_some() && entry.state != EntryState::Planned);
        match entry.filter(|_| started) {
            Some(entry) => after_end(entry),
            None => ProcessState::Starting,
        }
    } else if let Some(entry) = entry.filter(|entry| {
        matches!(entry.state, EntryState::Stopping | EntryState::Stopped)
            && entry.ended.is_some_and(|ended| !ended.requested)
    }) {
        // The keeper recorded that its app ended by itself and did not
        // restart it, or something killed the keeper while it stopped what
        // the app left, or `up` recorded a oneshot's completion.
        ended_by_itself(entry)
    } else if entry.is_some_and(|entry| {
        entry.host.is_some()
            && (entry.state == EntryState::Running
                || (entry.state == EntryState::Stopping && entry.ended.is_none()))
    }) {
        // The record names the process as running, or as stopping with no
        // end, and neither it nor its keeper is there: the keeper ended
        // before it recorded the end, as when something killed it. An end
        // that a running entry holds is an earlier crash's, which the
        // keeper restarted from.
        ProcessState::unrecorded()
    } else {
        ProcessState::Stopped
    })
}

/// Returns what a started host process whose keeper runs and whose app
/// has gone is doing, from its `entry`. The keeper restarts the app or
/// stops what is left of its group, as the restart policy that the entry
/// records says. Before the keeper records the end, the entry is still
/// `running`, and the process is restarting only when the policy restarts
/// it however it ended. A record without a policy, which an older phase
/// wrote, reads as restarting.
fn after_end(entry: &HostEntry) -> ProcessState {
    let restarts = |restart: &Restart, failed: bool| {
        matches!(
            after_exit(restart, failed, entry.restarts),
            AfterExit::Restart { .. }
        )
    };
    let ended = entry.ended.filter(|_| entry.state != EntryState::Running);
    match (&entry.restart, ended) {
        (_, Some(ended)) if ended.requested => ProcessState::Stopping,
        (None, _) => ProcessState::Restarting,
        (Some(restart), None) if restarts(restart, false) => ProcessState::Restarting,
        (Some(_), None) => ProcessState::Stopping,
        (Some(restart), Some(ended)) if restarts(restart, ended.exit != Some(Exit::Code(0))) => {
            ProcessState::Restarting
        }
        (Some(_), Some(_)) => ended_by_itself(entry),
    }
}

/// Returns the state of the host process of `entry`, which ended by itself
/// as its entry records: completed for a oneshot whose completion the entry
/// holds, and exited otherwise.
fn ended_by_itself(entry: &HostEntry) -> ProcessState {
    match entry.ended {
        Some(ended) if entry.completed.is_some() && ended.exit == Some(Exit::Code(0)) => {
            ProcessState::Completed
        }
        Some(ended) => exited(ended),
        None => ProcessState::unrecorded(),
    }
}

/// Returns the state of a process that ended by itself as `ended`.
const fn exited(ended: Ended) -> ProcessState {
    match ended.exit {
        Some(Exit::Signal(signal)) => ProcessState::killed(signal),
        Some(Exit::Code(code)) => ProcessState::exited(Some(code)),
        None => ProcessState::unrecorded(),
    }
}
