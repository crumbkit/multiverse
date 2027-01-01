//! `sweep`: stops what a workspace's run record names and phase no longer
//! supervises, and removes the record once everything is stopped.
//!
//! `sweep` stops keepers first, so that no keeper restarts its process,
//! then host processes. It stops a host process only when its pid and start
//! time both match the record, and on Linux only when the process started
//! in the current boot. It sends `TERM`, to the process's group when the
//! process leads its group and to the process alone otherwise, and waits up
//! to the kill wait for the process and its group to go. Then it sends
//! `KILL` and waits again. A process that is still there after that is
//! unstoppable, and the record keeps it. A process whose start time phase
//! may not read, as inside a sandbox, is unknown, and the record keeps it
//! unchanged. So is a process recorded without a boot id on a system whose
//! start times count from the boot, such as Linux.

use std::time::Duration;

use crate::clock::deadline_in;
use crate::engine::host::{HostRunner, HostStop, HostStopped};
use crate::error::PhaseError;
use crate::name::WorkspaceId;
use crate::record::process::{Identity, Processes};
use crate::record::run::{HostEntry, ObjectKey, RunRecord};
use crate::record::store::{Journal, RunStore};
use crate::record::{Role, Swept, SweptItem};

mod look;
#[cfg(test)]
mod tests;

use look::ours;

/// The waits of one sweep.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waits {
    /// How long `sweep` waits for the lifecycle lock.
    pub(crate) lock: Duration,
    /// How long `sweep` waits after `TERM`, and again after `KILL`.
    pub(crate) kill: Duration,
}

/// What `sweep` calls to find and stop the objects of a record.
#[derive(Clone, Copy)]
pub(crate) struct Reach<'a> {
    /// The process table, which tells what a recorded process is now.
    pub(crate) processes: &'a dyn Processes,
    /// The host runner, which stops a keeper and its process.
    pub(crate) host: &'a dyn HostRunner,
}

/// Sweeps the workspace `workspace`, as the module docs say. A workspace
/// with no record has nothing to sweep, and `sweep` takes no lock for it.
/// With `dry_run`, it reads the record without the lock, reports what it
/// would stop, and changes nothing, not even by reaping a child.
///
/// # Errors
///
/// Returns [`PhaseError::Busy`] when another operation holds the lock,
/// the errors of reading and writing the record, and
/// [`PhaseError::ProcessTable`] when phase cannot read or signal processes.
pub(crate) fn sweep(
    store: &RunStore,
    workspace: &WorkspaceId,
    dry_run: bool,
    reach: Reach<'_>,
    waits: Waits,
) -> Result<Swept, PhaseError> {
    let Some(record) = store.read(workspace)? else {
        return Ok(Swept::default());
    };
    if dry_run {
        let mut sweeper = Sweeper {
            journal: None,
            reach,
            waits,
        };
        return sweeper.run(&record);
    }
    let mut journal = Journal::open(store, workspace, waits.lock)?;
    let Some(record) = journal.record().cloned() else {
        return Ok(Swept::default());
    };
    let mut sweeper = Sweeper {
        journal: Some(&mut journal),
        reach,
        waits,
    };
    let swept = sweeper.run(&record)?;
    journal.finish()?;
    Ok(swept)
}

/// One sweep in progress.
struct Sweeper<'j, 's, 'a> {
    /// The journal that records each step, or `None` for a dry run.
    journal: Option<&'j mut Journal<'s>>,
    /// The process table and host runner.
    reach: Reach<'a>,
    /// The waits.
    waits: Waits,
}

impl Sweeper<'_, '_, '_> {
    /// Sweeps every object of `record`.
    fn run(&mut self, record: &RunRecord) -> Result<Swept, PhaseError> {
        let mut swept = Swept::default();
        let mut keepers = Vec::new();
        let mut processes = Vec::new();
        for (keeper, process) in record.host_pairs() {
            let (keeper, process) = self.host_pair(keeper, process)?;
            keepers.extend(keeper);
            processes.extend(process);
        }
        swept.items.extend(keepers);
        swept.items.extend(processes);
        Ok(swept)
    }

    /// Sweeps the keeper `keeper` and the host process `process` of one
    /// app process, either of which the record may lack. Each that phase
    /// can prove is its own is stopped through the host runner, which stops
    /// the keeper first so that it does not restart its process.
    fn host_pair(
        &mut self,
        keeper: Option<&HostEntry>,
        process: Option<&HostEntry>,
    ) -> Result<(Option<SweptItem>, Option<SweptItem>), PhaseError> {
        let keeper = keeper
            .map(|entry| self.look(Role::Keeper, entry, Identity::Gone))
            .transpose()?;
        // A keeper that is phase's own vouches for the group of its app
        // when the app's leader has gone.
        let voucher = keeper
            .as_ref()
            .and_then(|look| look.identity)
            .unwrap_or(Identity::Gone);
        let process = process
            .map(|entry| self.look(Role::Process, entry, voucher))
            .transpose()?;
        let (ours_keeper, ours_process) = (ours(keeper.as_ref()), ours(process.as_ref()));
        if (ours_keeper.is_some() || ours_process.is_some()) && self.journal.is_some() {
            for look in [&keeper, &process].into_iter().flatten() {
                if look.outcome.is_none() {
                    self.journal_step(|journal| journal.stopping(&look.key))?;
                }
            }
            let stop = HostStop {
                keeper: ours_keeper,
                app: ours_process,
                signal: crate::plan::restart::StopSignal::Term,
                grace: self.waits.kill,
                kill_wait: self.waits.kill,
            };
            let deadline = deadline_in(self.waits.kill.saturating_add(self.waits.kill));
            // The runner reports how the pair ended, and each process is
            // then looked at again, so each gets its own outcome.
            let _: HostStopped = self.reach.host.stop(&stop, deadline)?;
        }
        let keeper = keeper.map(|look| self.conclude(look)).transpose()?;
        let process = process.map(|look| self.conclude(look)).transpose()?;
        Ok((keeper, process))
    }

    /// Records that `key` is gone, unless this is a dry run.
    fn stopped(&mut self, key: &ObjectKey) -> Result<(), PhaseError> {
        self.journal_step(|journal| journal.stopped(key))
    }

    /// Runs `step` on the journal, unless this is a dry run.
    fn journal_step(
        &mut self,
        step: impl FnOnce(&mut Journal<'_>) -> Result<(), PhaseError>,
    ) -> Result<(), PhaseError> {
        match self.journal.as_deref_mut() {
            Some(journal) => step(journal),
            None => Ok(()),
        }
    }
}
