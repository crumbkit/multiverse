//! Whether Docker may still be creating a container that the run record
//! names.
//!
//! Docker lists a container only once its creation has finished, and it
//! finishes a creation whose client has gone. An `up` that ends while
//! Docker creates a container therefore leaves an entry whose container
//! nobody can find yet. That entry is open: `down` and `sweep` keep it, and
//! `status` shows it as stopping. They forget it once Docker shows the
//! container and they removed it, or once [`CREATION_WAIT`] has passed since
//! the stop that found it open. Docker offers no way to ask whether a
//! creation goes on, so a creation that takes longer is forgotten.
//!
//! `down`, `sweep` and `status` all use [`may_be_creating`].

use std::time::{Duration, SystemTime};

use crate::record::run::{ContainerEntry, EntryState};

/// How long after the first stop phase still expects a container that
/// Docker was creating when an `up` ended.
pub const CREATION_WAIT: Duration = Duration::from_secs(120);

/// How far phase got with the container of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Creation {
    /// phase planned the container and did not ask Docker for it, or
    /// Docker answered that it made none. The entry has no id and no hash.
    NeverAsked,
    /// phase was about to ask Docker for the container, or asked, and
    /// recorded no id. The entry has the hash of its part of the plan and
    /// no id.
    Asked,
    /// phase recorded the id of the container that Docker made.
    Created,
}

impl ContainerEntry {
    /// Returns how far phase got with the container.
    pub(crate) const fn creation(&self) -> Creation {
        match (&self.id, &self.plan_hash) {
            (Some(_), _) => Creation::Created,
            (None, Some(_)) => Creation::Asked,
            (None, None) => Creation::NeverAsked,
        }
    }
}

/// Reports whether Docker may still be creating the container of `entry`,
/// when it does not list the container. `written` is when the run record
/// was last written, or `None` for a record that this operation made, and
/// `now` is the time by the same clock.
///
/// An entry that phase asked Docker for is open while it is planned, and
/// for [`CREATION_WAIT`] after the stop that wrote it as stopping. A record
/// written in the future counts as just written.
pub(crate) fn may_be_creating(
    entry: &ContainerEntry,
    written: Option<SystemTime>,
    now: SystemTime,
) -> bool {
    if entry.creation() != Creation::Asked {
        return false;
    }
    match entry.state {
        EntryState::Planned => true,
        EntryState::Stopping => written.is_none_or(|written| {
            now.duration_since(written)
                .map_or(true, |age| age <= CREATION_WAIT)
        }),
        EntryState::Running | EntryState::Stopped => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::{CREATION_WAIT, Creation, may_be_creating};
    use crate::record::run::{ContainerEntry, EntryState, PlanHash};
    use crate::record::testing::{app, process};

    /// Returns the entry of a container in `state`, with a hash when phase
    /// `asked` Docker for it.
    fn entry(state: EntryState, asked: bool) -> ContainerEntry {
        ContainerEntry {
            app: app("db"),
            process: process("server"),
            name: "mxv-db-server".parse().unwrap(),
            state,
            id: None,
            plan_hash: asked.then(|| PlanHash::new([7; 32])),
            ready: None,
        }
    }

    /// Reports whether `entry` is open `age` after the record was written.
    fn open_after(entry: &ContainerEntry, age: Duration) -> bool {
        let written = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        may_be_creating(entry, Some(written), written + age)
    }

    #[test]
    fn an_entry_that_phase_never_asked_docker_for_is_not_open() {
        for state in [EntryState::Planned, EntryState::Stopping] {
            let entry = entry(state, false);
            assert_eq!(entry.creation(), Creation::NeverAsked);
            assert!(!open_after(&entry, Duration::ZERO), "{state:?}");
        }
    }

    #[test]
    fn a_planned_entry_that_phase_asked_docker_for_is_open_at_any_age() {
        let entry = entry(EntryState::Planned, true);
        assert_eq!(entry.creation(), Creation::Asked);
        assert!(open_after(&entry, CREATION_WAIT * 100));
    }

    #[test]
    fn a_stopping_entry_closes_once_the_creation_wait_has_passed() {
        let entry = entry(EntryState::Stopping, true);
        assert!(open_after(&entry, CREATION_WAIT));
        assert!(!open_after(&entry, CREATION_WAIT + Duration::from_secs(1)));
    }

    #[test]
    fn a_stopping_entry_of_a_record_written_in_the_future_is_open() {
        let entry = entry(EntryState::Stopping, true);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let later = Some(now + Duration::from_secs(3_600));
        assert!(may_be_creating(&entry, later, now));
    }

    #[test]
    fn an_entry_with_an_id_is_not_open() {
        let mut entry = entry(EntryState::Stopping, true);
        entry.id = Some("c0".repeat(32).try_into().unwrap());
        assert_eq!(entry.creation(), Creation::Created);
        assert!(!open_after(&entry, Duration::ZERO));
    }
}
