//! A flag that asks a running operation to stop what it started.
//!
//! Most one-shot children stop as soon as the flag is set. A child whose
//! answer phase needs, such as the `docker compose up` that asks Docker for a
//! container, runs through [`Cancel::patiently`] and may end by itself for a
//! while first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use crate::clock::{deadline_in, now};

#[cfg(test)]
mod tests;

/// A flag that a caller sets, for example from a thread that reads the
/// signals of a Ctrl-C, to ask `up`, `restart` or `exec` to stop. `up` then
/// stops what that call started. Clones share one flag.
///
/// The flag also holds the cancel that each child process of phase's
/// one-shot runs watches, so [`Cancel::cancel`] stops such a run at once.
/// [`Cancel::cancel`] takes a lock, so a signal handler must not call it;
/// call it from an ordinary thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel {
    /// Whether the flag is set.
    flag: Arc<AtomicBool>,
    /// The cancel that phase's one-shot child processes watch.
    runs: crumbkit_process::Cancel,
    /// The children that may end by themselves after the flag is set.
    patient: Arc<Patient>,
}

/// How long [`Cancel::insist`] waits for the children that it ends. Each gets
/// `SIGKILL`, so it is gone long before.
const INSIST_WAIT: Duration = Duration::from_secs(2);

/// The children that run through [`Cancel::patiently`].
#[derive(Debug, Default)]
struct Patient {
    /// What the threads that watch those children wait for.
    state: Mutex<PatientState>,
    /// Tells of each change of `state` and of each child's end.
    changed: Condvar,
}

/// The state of [`Patient`].
#[derive(Debug, Default)]
struct PatientState {
    /// Whether the flag is set.
    cancelled: bool,
    /// Whether [`Cancel::insist`] was called.
    insisted: bool,
    /// How many of the children run.
    running: usize,
}

impl Patient {
    /// Returns the state, whose data stays usable after a panic.
    fn state(&self) -> MutexGuard<'_, PatientState> {
        // BASE-50: each write sets a flag or changes the count in one step,
        // so a panic while the lock is held leaves no state half-changed.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a change of `state` for at most `longest`, and returns the
    /// state after it.
    fn changed_within<'a>(
        &self,
        state: MutexGuard<'a, PatientState>,
        longest: Duration,
    ) -> MutexGuard<'a, PatientState> {
        let waited = self.changed.wait_timeout(state, longest);
        // BASE-50: the state is never half-changed, as `state` above says.
        waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Waits until the flag is set, and then until `patience` has passed or
    /// the caller insists, and stops the child through `late`. It returns
    /// early when the child has `ended`.
    fn watch(&self, patience: Duration, ended: &AtomicBool, late: &crumbkit_process::Cancel) {
        let ended = || ended.load(Ordering::SeqCst);
        let mut state = self.state();
        while !state.cancelled && !ended() {
            state = self.changed_within(state, Duration::MAX);
        }
        let deadline = deadline_in(patience);
        while !state.insisted && !ended() {
            let left = deadline.saturating_duration_since(now());
            if left.is_zero() {
                break;
            }
            state = self.changed_within(state, left);
        }
        drop(state);
        late.cancel();
    }
}

/// One child of [`Cancel::patiently`], which counts as running until this
/// drops, also after a panic.
struct Running<'a> {
    /// The children.
    patient: &'a Patient,
    /// Whether the child has ended.
    ended: &'a AtomicBool,
}

impl<'a> Running<'a> {
    /// Counts the child, which `ended` belongs to, among `patient`.
    fn new(patient: &'a Patient, ended: &'a AtomicBool) -> Self {
        patient.state().running += 1;
        Self { patient, ended }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut state = self.patient.state();
        // The flag is set under the lock, so no watcher misses it between its
        // check and its wait.
        self.ended.store(true, Ordering::SeqCst);
        state.running = state.running.saturating_sub(1);
        drop(state);
        self.patient.changed.notify_all();
    }
}

impl Cancel {
    /// Returns a flag that is not set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the flag and stops every one-shot child process that watches
    /// it. A `docker compose up` may end by itself for at most 5 seconds
    /// first, because phase needs Docker's answer to know whether it creates a
    /// container. Setting the flag again has no further effect.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.patient.state().cancelled = true;
        self.patient.changed.notify_all();
        self.runs.cancel();
    }

    /// Ends each child that [`Cancel::cancel`] still lets end by itself, and
    /// returns once they are gone, or after 2 seconds. A program that ends
    /// itself on a second Ctrl-C calls this first: such a child runs in a
    /// process group of its own, so no signal of the terminal reaches it, and
    /// it would outlive the program.
    pub fn insist(&self) {
        let mut state = self.patient.state();
        state.insisted = true;
        state.cancelled = true;
        self.patient.changed.notify_all();
        let deadline = deadline_in(INSIST_WAIT);
        while state.running > 0 {
            let left = deadline.saturating_duration_since(now());
            if left.is_zero() {
                return;
            }
            state = self.patient.changed_within(state, left);
        }
    }

    /// Calls `run`, which runs one child until it ends or until the cancel
    /// that it gets is cancelled, and returns what `run` returned. That cancel
    /// is cancelled once `patience` has passed since the flag was set, and at
    /// once by [`Cancel::insist`]. When no thread can watch the child, it
    /// stops as soon as the flag is set.
    pub(crate) fn patiently<T>(
        &self,
        patience: Duration,
        run: impl FnOnce(&crumbkit_process::Cancel) -> T,
    ) -> T {
        let late = crumbkit_process::Cancel::new();
        let ended = AtomicBool::new(false);
        thread::scope(|threads| {
            let running = Running::new(&self.patient, &ended);
            let watched = thread::Builder::new()
                .name("phase-patience".to_owned())
                .spawn_scoped(threads, || self.patient.watch(patience, &ended, &late))
                .is_ok();
            let ran = run(if watched { &late } else { &self.runs });
            drop(running);
            ran
        })
    }

    /// Reports whether the flag is set.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Returns the cancel that a one-shot child process watches, which
    /// [`Cancel::cancel`] cancels.
    pub(crate) const fn runs(&self) -> &crumbkit_process::Cancel {
        &self.runs
    }
}

/// Two flags are equal when they are clones of one flag, so setting either
/// sets both.
impl PartialEq for Cancel {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.flag, &other.flag)
    }
}

impl Eq for Cancel {}
