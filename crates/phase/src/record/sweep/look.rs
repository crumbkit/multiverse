//! Looks at a keeper or host process that the record names, and says what
//! `sweep` found and what came of the stop. A look never signals.

use super::Sweeper;
use crate::error::PhaseError;
use crate::record::process::{self, Identity, vouched};
use crate::record::run::{Ended, EntryState, HostEntry, HostProcess, ObjectKey};
use crate::record::{Handle, Role, SweepOutcome, SweptItem};

impl Sweeper<'_, '_, '_> {
    /// Looks at the keeper or host process `entry` in `role`, and records
    /// it as stopped when nothing of it is left. `keeper` is what the
    /// process's keeper is, which vouches for the process's group when the
    /// keeper is phase's own. A group whose leader has gone and that
    /// nothing vouches for is unknown, and the sweep never signals it.
    pub(super) fn look<'e>(
        &mut self,
        role: Role,
        entry: &'e HostEntry,
        keeper: Identity,
    ) -> Result<Look<'e>, PhaseError> {
        let key = match role {
            Role::Keeper => ObjectKey::Keeper(entry.app.clone(), entry.process.clone()),
            Role::Process => ObjectKey::Process(entry.app.clone(), entry.process.clone()),
        };
        let mut identity = None;
        let outcome = match &entry.host {
            _ if entry.state == EntryState::Stopped => Some(SweepOutcome::Gone),
            // phase never signals pid or group 0 or 1, so it cannot stop
            // such a process and leaves the entry as it is.
            Some(host) if !process::signallable(host) => Some(SweepOutcome::Unknown),
            None => {
                self.stopped(&key)?;
                Some(SweepOutcome::Gone)
            }
            Some(host) => match *identity.insert(vouched(keeper, self.identify(host)?)) {
                Identity::Gone => {
                    self.found_gone(&key, entry)?;
                    Some(SweepOutcome::Gone)
                }
                Identity::Reused => {
                    self.found_gone(&key, entry)?;
                    Some(SweepOutcome::PidReused)
                }
                Identity::Unknown | Identity::LeaderGone => Some(SweepOutcome::Unknown),
                Identity::Ours if self.journal.is_none() => Some(SweepOutcome::WouldStop),
                Identity::Ours => None,
            },
        };
        Ok(Look {
            role,
            entry,
            key,
            identity,
            outcome,
        })
    }

    /// Returns the item of `look`. A process that phase tried to stop is
    /// looked at again: it is stopped when nothing of it is left, and
    /// unstoppable otherwise.
    pub(super) fn conclude(&mut self, look: Look<'_>) -> Result<SweptItem, PhaseError> {
        let handle = look
            .entry
            .host
            .as_ref()
            .map(|host| Handle::pid(host.pid, host.started_at_us));
        let outcome = match (look.outcome, &look.entry.host) {
            (Some(outcome), _) => outcome,
            (None, None) => SweepOutcome::Gone,
            (None, Some(host)) => match self.identify(host)? {
                Identity::Gone | Identity::Reused => {
                    self.stopped(&look.key)?;
                    SweepOutcome::Stopped
                }
                Identity::Unknown => SweepOutcome::Unknown,
                // The sweep found this process to be its own and tried to
                // stop it, so members left in its group after the leader
                // ended are its own too.
                Identity::Ours | Identity::LeaderGone => SweepOutcome::Unstoppable,
            },
        };
        Ok(SweptItem::new(
            look.entry.app.clone(),
            look.entry.process.clone(),
            look.role,
            handle,
            outcome,
        ))
    }

    /// Returns what the recorded process `host` is now. A dry run reaps
    /// nothing.
    fn identify(&self, host: &HostProcess) -> Result<Identity, PhaseError> {
        let processes = self.reach.processes;
        if self.journal.is_some() {
            processes.reap(host.pid);
        }
        process::identify(processes, host)
    }

    /// Records that `key`, whose entry is `entry`, is gone, unless this is
    /// a dry run. A host process that the record names as running ended
    /// while nothing recorded how, so its entry records an end with no
    /// exit that no stop request caused, which replaces an earlier crash.
    fn found_gone(&mut self, key: &ObjectKey, entry: &HostEntry) -> Result<(), PhaseError> {
        if matches!(key, ObjectKey::Process(..)) && entry.state == EntryState::Running {
            return self.journal_step(|journal| journal.stopped_after(key, Ended::by_itself(None)));
        }
        self.stopped(key)
    }
}

/// A keeper or host process that a sweep has looked at.
pub(super) struct Look<'e> {
    /// Whether it is a keeper or a process.
    role: Role,
    /// Its record entry.
    entry: &'e HostEntry,
    /// Its key in the record.
    pub(super) key: ObjectKey,
    /// What it was found to be, when the sweep read the process table.
    pub(super) identity: Option<Identity>,
    /// Its outcome when the sweep leaves it alone, or `None` when it is
    /// running and phase stops it.
    pub(super) outcome: Option<SweepOutcome>,
}

/// Returns the recorded process of `look` when the sweep stops it.
pub(super) fn ours<'e>(look: Option<&Look<'e>>) -> Option<&'e HostProcess> {
    look.filter(|look| look.outcome.is_none())
        .and_then(|look| look.entry.host.as_ref())
}
