//! What tells the program that links phase that `up` has waited long for a
//! process to become ready.
//!
//! The notice changes nothing that `up` does. It comes at most once for each
//! wait, after a look that found the process neither ready nor failed, so none
//! comes for a process whose wait has ended.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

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
/// runs the operation, and waits until it returns. A process without a
/// readiness probe that is no oneshot gives no notice, because phase only
/// watches it for the start grace.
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

/// Whether a wait has given its notice.
#[derive(Debug, Default)]
pub(crate) struct Told(bool);

impl Told {
    /// Gives `notice` for `process` of `app`, unless this wait has given it,
    /// `waited` is no longer than the notice allows, or nothing tells when the
    /// process is ready. Call it only while the wait goes on.
    pub(crate) fn tell(
        &mut self,
        notice: Option<&WaitNotice>,
        waited: Duration,
        app: &AppName,
        process: &ProcessPlan,
    ) {
        let checked =
            process.ready.is_some() || matches!(process.kind, ProcessKind::Oneshot { .. });
        if let Some(notice) = notice
            && checked
            && !self.0
            && waited > notice.after
        {
            self.0 = true;
            (notice.tell)(LongWait {
                app,
                process: &process.name,
                limit: process.ready_timeout,
            });
        }
    }
}

#[cfg(test)]
mod tests;
