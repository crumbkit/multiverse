//! What tells the program that links phase that `up` has waited long for a
//! process to become ready.
//!
//! The notice changes nothing that `up` does. It comes at most once for each
//! wait, after a look that found the process neither ready nor failed, so none
//! comes for a process whose wait has ended. The time that the notice takes
//! counts towards the ready timeout of no process, so a terminal that holds
//! back what the notice writes makes no start fail.

use std::cell::Cell;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::clock::now;
use crate::name::{AppName, ProcessName};
use crate::plan::{ProcessKind, ProcessPlan};

/// A process that `up` or `restart` has waited long for, and still waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LongWait<'a> {
    /// The process's app.
    pub app: &'a AppName,
    /// The process.
    pub process: &'a ProcessName,
    /// How long phase waits for the process in all, its
    /// [`ready_timeout`](ProcessPlan::ready_timeout).
    pub limit: Duration,
}

/// What phase calls once it has waited longer than a given time for a process
/// to become ready, or for a oneshot to exit. phase calls it on the thread that
/// runs the operation, and waits until it returns. That time counts towards no
/// ready timeout. The call must not panic, because a panic ends the operation
/// before phase stops what it started.
///
/// A process without a readiness probe that is no oneshot gives no notice,
/// because phase only watches it for the start grace. Neither does a process
/// whose ready timeout is no longer than the time before the call.
#[derive(Clone)]
pub struct WaitNotice {
    /// How long phase waits before the call. The time in which phase could not
    /// look at the process, as while it started another app, does not count.
    after: Duration,
    /// What phase calls.
    tell: Arc<dyn Fn(LongWait<'_>) + Send + Sync>,
}

impl WaitNotice {
    /// Returns the notice that calls `tell` once for each process that phase
    /// has waited for longer than `after`.
    pub fn new(after: Duration, tell: impl Fn(LongWait<'_>) + Send + Sync + 'static) -> Self {
        Self {
            after,
            tell: Arc::new(tell),
        }
    }
}

impl fmt::Debug for WaitNotice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WaitNotice")
            .field("after", &self.after)
            .finish_non_exhaustive()
    }
}

/// The notice of one operation, with how long its calls have taken.
#[derive(Clone, Debug)]
pub(crate) struct Notices {
    /// What the operation gives.
    notice: WaitNotice,
    /// How long the calls have taken together.
    took: Cell<Duration>,
}

impl Notices {
    /// Returns `notice` for an operation that has not given it yet.
    pub(crate) const fn new(notice: WaitNotice) -> Self {
        Self {
            notice,
            took: Cell::new(Duration::ZERO),
        }
    }

    /// Returns how long the calls of the operation have taken together.
    pub(crate) fn took(&self) -> Duration {
        self.took.get()
    }
}

/// Whether a wait has given its notice.
#[derive(Debug, Default)]
pub(crate) struct Told(bool);

impl Told {
    /// Gives the notice of `notices` for `process` of `app`, and returns how
    /// long the call took. It gives none and returns zero when this wait has
    /// given it, when `waited` or the process's ready timeout is no longer than
    /// the notice allows, and when nothing tells that the process is ready.
    /// Call it only while the wait goes on.
    pub(crate) fn tell(
        &mut self,
        notices: Option<&Notices>,
        waited: Duration,
        app: &AppName,
        process: &ProcessPlan,
    ) -> Duration {
        let checked =
            process.ready.is_some() || matches!(process.kind, ProcessKind::Oneshot { .. });
        let Some(Notices { notice, took }) = notices else {
            return Duration::ZERO;
        };
        if self.0 || !checked || waited.min(process.ready_timeout) <= notice.after {
            return Duration::ZERO;
        }
        self.0 = true;
        let before = now();
        (notice.tell)(LongWait {
            app,
            process: &process.name,
            limit: process.ready_timeout,
        });
        let call = now() - before;
        took.set(took.get() + call);
        call
    }
}

#[cfg(test)]
mod tests;
