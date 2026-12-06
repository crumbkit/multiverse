//! mxv's handling of `SIGINT` and `SIGTERM` for the whole run.
//!
//! [`start_usage_log`] starts the usage log with
//! `crumbkit_usage::start_under`, so the usage log takes no signal of its
//! own, and starts one thread that takes both signals. Outside a task the
//! thread does what the usage log's own thread did: it writes the run's
//! line with `"interrupted": true` and ends mxv as the signal ends a
//! process. It leaves `SIGINT` alone once a child holds the terminal, as
//! crumbkit's `handed_over` reports, because Ctrl-C then belongs to the
//! child.
//!
//! While a task of `mxv run` holds its place, a [`TermWatch`] holds the
//! task's cancel flag, and a `SIGTERM` sets the flag in place of ending
//! mxv. phase then sends the task `TERM`, and `KILL` when it still runs
//! after phase's kill wait, and returns. The place ends, and
//! [`TermWatch::end`] writes the line and ends mxv as `SIGTERM` ends it.
//!
//! [`cancels`] says which signal cancels which kind of place. The
//! admission's thread asks it about `SIGINT`, `SIGHUP` and `SIGQUIT`, and
//! [`TermWatch::start`] about `SIGTERM`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};

use multiverse::phase::Cancel;
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use signal_hook::iterator::Signals;

#[cfg(test)]
mod tests;

/// The kind of work that holds a deadband place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The builds of `mxv up` and `mxv restart`, which a caught `SIGINT`,
    /// `SIGHUP` or `SIGQUIT` cancels.
    Build,
    /// A task of `mxv run`. It shares mxv's process group, so the terminal
    /// signals it directly, and only a `SIGTERM` to mxv cancels it.
    Task,
    /// A command of `mxv exec` with no unit. It shares mxv's process group
    /// as a task does, and no signal to mxv cancels it, so it runs on after
    /// a `SIGTERM` to mxv alone.
    Command,
}

/// Reports whether `signal`, caught by mxv while work of `kind` holds its
/// place, cancels that work.
pub(crate) const fn cancels(kind: Kind, signal: i32) -> bool {
    match kind {
        Kind::Build => signal == SIGINT || signal == SIGHUP || signal == SIGQUIT,
        Kind::Task => signal == SIGTERM,
        Kind::Command => false,
    }
}

/// The function that writes the usage line with `"interrupted": true`,
/// which `crumbkit_usage::start_under` gives when it installs the log.
static WRITE_LINE: OnceLock<fn()> = OnceLock::new();

/// Whether this module's thread takes `SIGINT`, which [`Hands`] reports to
/// crumbkit.
static LISTENS: AtomicBool = AtomicBool::new(false);

/// Whether a child holds the terminal, so Ctrl-C belongs to it.
static HELD: AtomicBool = AtomicBool::new(false);

/// The cancel flag of the running task, and whether a `SIGTERM` set it.
static WATCHED: Mutex<Watched> = Mutex::new(Watched {
    cancel: None,
    terminated: false,
});

/// What [`WATCHED`] holds.
struct Watched {
    /// The running task's cancel flag, or `None` outside a task.
    cancel: Option<Cancel>,
    /// Whether a `SIGTERM` set the flag.
    terminated: bool,
}

/// Returns [`WATCHED`], whose data stays usable after a panic.
fn watched() -> MutexGuard<'static, Watched> {
    WATCHED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The observer that tells this module when a child takes the terminal,
/// and tells crumbkit that this module takes `SIGINT`, so a hand-over
/// installs no `SIGINT` handler of its own.
struct Hands;

impl crumbkit::events::Observer for Hands {
    fn handed_over(&self) {
        HELD.store(true, Ordering::SeqCst);
    }

    fn taken_back(&self) {
        HELD.store(false, Ordering::SeqCst);
    }

    fn handles_interrupt(&self) -> bool {
        LISTENS.load(Ordering::SeqCst)
    }
}

/// The one [`Hands`] observer.
static HANDS: Hands = Hands;

/// Starts the usage log of this run and the thread that takes `SIGINT` and
/// `SIGTERM`, and returns the guard that writes the run's line when `main`
/// returns.
///
/// The thread takes `SIGINT` only when crumbkit installed the observer
/// that reports a child's hand-over, so a run with no free observer slot
/// leaves `SIGINT` to the admission's handlers. When the thread cannot
/// start, both signals keep their default action and end mxv with no line.
pub fn start_usage_log() -> crumbkit_usage::Log {
    let log = crumbkit_usage::start_under(|write| {
        // Only the first log's function is kept, and only one log starts.
        let _ = WRITE_LINE.set(write);
    });
    let taken: &'static [i32] = if crumbkit::events::observe(&HANDS).installed() {
        &[SIGINT, SIGTERM]
    } else {
        &[SIGTERM]
    };
    listen(taken);
    log
}

/// Starts the thread that takes `taken`, and returns once it listens.
fn listen(taken: &'static [i32]) {
    let (listening, listens) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("mxv-signals".to_owned())
        .spawn(move || {
            let signals = Signals::new(taken).ok();
            if signals.is_some() && taken.contains(&SIGINT) {
                LISTENS.store(true, Ordering::SeqCst);
            }
            let _ = listening.send(());
            let Some(mut signals) = signals else {
                return;
            };
            for signal in signals.forever() {
                if signal == SIGTERM && cancel_task() {
                    continue;
                }
                if signal == SIGINT && HELD.load(Ordering::SeqCst) {
                    continue;
                }
                end(signal);
            }
        });
    if spawned.is_ok() {
        // The thread sends once it listens, and a thread that ended early
        // drops the sender, which ends the wait too.
        let _ = listens.recv();
    }
}

/// Sets the running task's cancel flag and notes the `SIGTERM`, or returns
/// false outside a task.
fn cancel_task() -> bool {
    let mut watched = watched();
    let Some(cancel) = &watched.cancel else {
        return false;
    };
    cancel.cancel();
    watched.terminated = true;
    true
}

/// Writes the usage line with `"interrupted": true` and ends mxv as
/// `signal` ends a process. When the default action cannot be taken, mxv
/// runs on.
fn end(signal: i32) {
    let _ending = Ending(signal);
    if let Some(write) = WRITE_LINE.get() {
        write();
    }
}

/// The guard that ends mxv with its signal when it drops, so a panic while
/// the line is written still ends mxv.
struct Ending(i32);

impl Drop for Ending {
    fn drop(&mut self) {
        drop(signal_hook::low_level::emulate_default_handler(self.0));
    }
}

/// The watch of a running task: while it lives, a `SIGTERM` to mxv
/// cancels the task in place of ending mxv.
pub(crate) struct TermWatch(());

impl TermWatch {
    /// Watches `cancel` when `SIGTERM` cancels work of `kind`, and returns
    /// `None` otherwise, so a `SIGTERM` still ends mxv at once.
    pub(crate) fn start(kind: Kind, cancel: &Cancel) -> Option<Self> {
        if !cancels(kind, SIGTERM) {
            return None;
        }
        let mut watched = watched();
        watched.cancel = Some(cancel.clone());
        watched.terminated = false;
        Some(Self(()))
    }

    /// Ends the watch once the task has ended and its place has ended.
    /// When a `SIGTERM` cancelled the task, it writes the usage line and
    /// ends mxv as `SIGTERM` ends a process.
    pub(crate) fn end(self) {
        let terminated = {
            let mut watched = watched();
            watched.cancel = None;
            std::mem::take(&mut watched.terminated)
        };
        if terminated {
            end(SIGTERM);
        }
    }
}

impl Drop for TermWatch {
    fn drop(&mut self) {
        watched().cancel = None;
    }
}
