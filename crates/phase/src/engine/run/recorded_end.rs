//! Waits until the run record holds the end of a process that `up` saw end
//! and did not start.
//!
//! The keeper of such a process reads how it exited and writes that into the
//! record, for which it needs the lifecycle lock. `up` holds the lock while it
//! runs, so the keeper can write only after it. `up` therefore waits for the
//! keeper before it reports the failure, and `status` shows the exit from then
//! on. The wait has a limit of [`MOST_WAIT`] and changes no outcome.

use std::time::Duration;

use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, deadline_in, now, pause};
use crate::engine::run::Engine;
use crate::engine::run::stop::Target;
use crate::name::WorkspaceId;
use crate::record::process::Identity;
use crate::record::run::EntryState;
use crate::record::store::RunStore;

/// The longest that `up` waits for the keepers of the processes that it saw
/// end. A keeper looks for the lock every 20 milliseconds and writes twice, so
/// it needs about a tenth of a second on an idle machine.
pub(super) const MOST_WAIT: Duration = Duration::from_secs(5);

impl Engine<'_> {
    /// Waits until the record of `workspace` in `store` holds the end of each
    /// process of `ended`, at most [`MOST_WAIT`] in all, or until `cancel` is
    /// set. It takes no lock, and the caller must hold none. It waits for
    /// nothing when `ended` is empty.
    pub(super) fn await_recorded_ends(
        &self,
        store: &RunStore,
        workspace: &WorkspaceId,
        ended: &[Target],
        cancel: &Cancel,
    ) {
        let deadline = deadline_in(MOST_WAIT);
        while now() < deadline
            && !cancel.is_cancelled()
            && ended
                .iter()
                .any(|target| self.end_is_coming(store, workspace, target))
        {
            pause(POLL_INTERVAL);
        }
    }

    /// Reports whether the record does not hold the end of `target` yet and
    /// its keeper, which writes it, still runs. A record that cannot be read
    /// has nothing to wait for. One that names another process of the entry
    /// has heard of the end, because the keeper restarted the process.
    fn end_is_coming(&self, store: &RunStore, workspace: &WorkspaceId, target: &Target) -> bool {
        let Ok(Some(record)) = store.read(workspace) else {
            return false;
        };
        let (_, entry) = record.host_pair(&target.app, &target.process);
        let waits = entry
            .is_some_and(|entry| entry.state != EntryState::Stopped && entry.host == target.host);
        waits
            && target.keeper.as_ref().is_some_and(|keeper| {
                self.host
                    .identity(keeper)
                    .is_ok_and(|identity| identity == Identity::Ours)
            })
    }
}
