//! Watches a container through reads of its state until it ends.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crate::clock::now;
use crate::engine::container::OwnedContainer;
use crate::engine::container::objects::{ContainerState, reinspect};

/// The shortest time between two reads of a waiting container's state.
pub(crate) const STATE_INTERVAL: Duration = Duration::from_millis(250);

/// Reads the state of a waiting container at most once each
/// [`STATE_INTERVAL`], and remembers its exit code.
pub(super) struct Watcher<'a> {
    /// Reads the container's state once.
    read: Box<dyn Fn() -> Seen + 'a>,
    /// When the state was last read.
    last: Cell<Option<Instant>>,
    /// Whether the container has ended.
    ended: Cell<bool>,
    /// When the last read that found the container running began.
    running_since: Cell<Option<Instant>>,
    /// The exit code that docker reported, once the container exited.
    code: Cell<Option<i32>>,
}

impl<'a> Watcher<'a> {
    /// Returns the watcher of the container whose state `read` reads, as
    /// [`read_state`] does.
    pub(super) fn new(read: impl Fn() -> Seen + 'a) -> Self {
        Self {
            read: Box::new(read),
            last: Cell::new(None),
            ended: Cell::new(false),
            running_since: Cell::new(None),
            code: Cell::new(None),
        }
    }

    /// Reports whether docker no longer has the container, or the container
    /// exited, is restarting, or has restarted since it was created, as
    /// [`seen`] reads the state. A read that fails reports the container
    /// as not ended, and a later read reports it again.
    pub(super) fn ended(&self) -> bool {
        if self.ended.get() {
            return true;
        }
        let at = now();
        if self
            .last
            .get()
            .is_some_and(|last| at.saturating_duration_since(last) < STATE_INTERVAL)
        {
            return false;
        }
        self.last.set(Some(at));
        match (self.read)() {
            Seen::Ended(code) => {
                self.ended.set(true);
                self.code.set(code);
            }
            Seen::Running => self.running_since.set(Some(at)),
            Seen::Unsure => {}
        }
        self.ended.get()
    }

    /// Makes the next call of [`ended`](Self::ended) read the state at
    /// once, however recent the last read is.
    pub(super) fn read_next(&self) {
        self.last.set(None);
    }

    /// Returns when the last read that found the container running began.
    /// Docker takes the state it reports after the read begins, so the
    /// container ran at least until then.
    pub(super) fn running_since(&self) -> Option<Instant> {
        self.running_since.get()
    }

    /// Returns the exit code of a container that exited.
    pub(super) fn code(&self) -> Option<i32> {
        self.code.get()
    }
}

/// What one read of a waiting container's state tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// The container has ended, with the exit code that docker reported
    /// when it exited.
    Ended(Option<i32>),
    /// The container runs.
    Running,
    /// The read failed or shows neither, so a later read decides.
    Unsure,
}

/// Reads the state of `container` once and returns what the read tells. A
/// read that fails proves nothing.
pub(super) fn read_state(container: &OwnedContainer) -> Seen {
    reinspect(container).map_or(Seen::Unsure, |read| {
        seen(read.map(|inspected| (inspected.state, inspected.restarts)))
    })
}

/// Returns what a read that found the container in `state` after
/// `restarts` restarts tells, or `None` when docker no longer has it. A
/// container that docker no longer has, that exited, that Docker is
/// restarting, or that Docker has restarted has ended. Docker restarts a
/// container that exits under its restart policy, so a container that
/// crashes in a loop never shows as exited, and its first exit ends the
/// wait. Only `running` counts as running. A paused container, one that
/// docker created and has not started, and one in a state phase does not
/// know, such as `removing`, prove nothing about the start grace.
pub(super) fn seen(read: Option<(ContainerState, u32)>) -> Seen {
    match read {
        None => Seen::Ended(None),
        Some((ContainerState::Exited(code), _)) => Seen::Ended(Some(code)),
        Some((ContainerState::Restarting, _)) => Seen::Ended(None),
        Some((_, restarts)) if restarts > 0 => Seen::Ended(None),
        Some((ContainerState::Running, _)) => Seen::Running,
        Some((ContainerState::Paused | ContainerState::Created | ContainerState::Unknown, _)) => {
            Seen::Unsure
        }
    }
}
