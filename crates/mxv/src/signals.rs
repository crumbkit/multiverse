//! mxv's handling of `SIGINT`, `SIGTERM`, `SIGHUP` and `SIGQUIT` for the
//! whole run. This module holds mxv's only signal handlers.
//!
//! [`start_usage_log`] starts the usage log with
//! `crumbkit_usage::start_under`, so the usage log takes no signal of its
//! own. It then reads which of the four signals mxv started out ignoring,
//! as `nohup` ignores `SIGHUP`, and starts one thread that takes the
//! others. A signal that mxv started out ignoring stays ignored, in mxv and
//! in every program that mxv runs.
//!
//! While no work is open, a signal makes the thread write the run's usage
//! line with `"interrupted": true` and end mxv as the signal ends a
//! process. Once mxv has handed the terminal to a child, as `mxv proxy
//! trust` hands it to `caddy trust`, `SIGINT` from Ctrl-C belongs to the
//! child, which shares mxv's process group, and mxv waits for it.
//!
//! A [`Cancelling`] opens work of a [`Kind`]. While it is open, a signal
//! that [`cancels`] says cancels that kind records its number and then sets
//! the work's [`Cancel`], and phase stops what the work started. When phase
//! still waits for a container's `docker compose`, the `waiting` module says
//! so on standard error. A second
//! such signal ends a `docker compose` that phase still waits for, and then
//! mxv, and leaves the rest running. Any other
//! signal is noted and leaves mxv waiting for the work, because the work
//! shares mxv's process group, so a signal that the terminal or a
//! supervisor sends to that group reaches the work's processes as well.
//! Work in a process group or a session of its own is cancelled by each
//! of the four signals, because no signal to mxv's group reaches it.
//! [`Cancelling::end`]
//! returns the recorded signal. When a `SIGTERM` cancelled work other than
//! a build, or any signal cancelled a follow of a log, it writes the usage
//! line and ends mxv as that signal ends it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};

use multiverse::phase::Cancel;
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use signal_hook::iterator::Signals;

#[cfg(test)]
mod tests;
mod waiting;

/// The signals that this module takes, unless mxv started out ignoring
/// them.
const TAKEN: [i32; 4] = [SIGINT, SIGTERM, SIGHUP, SIGQUIT];

/// The kind of work that a [`Cancelling`] opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The builds of `mxv up` and `mxv restart` and the start of their
    /// units, which every signal of [`TAKEN`] cancels.
    Build,
    /// A task of `mxv run` with a terminal, as a standard stream or as
    /// mxv's controlling terminal. It shares mxv's process group, so the
    /// terminal signals it directly, and only a `SIGTERM` to mxv cancels
    /// it.
    Task,
    /// An unsandboxed command of `mxv exec` with a terminal, which shares
    /// mxv's process group, and which only a `SIGTERM` to mxv cancels, as
    /// for a task.
    Command,
    /// A task of `mxv run`, or an unsandboxed command of `mxv exec`,
    /// without a terminal and with no controlling terminal, which phase
    /// runs in a process group of its own. No signal to mxv's process group
    /// reaches it, so every signal of [`TAKEN`] cancels it.
    Grouped,
    /// A command of `mxv exec` that runs under a sandbox in a session of
    /// its own, which the terminal's signals do not reach, so every signal
    /// of [`TAKEN`] cancels it.
    SandboxedCommand,
    /// A read or follow of a log by `mxv logs`. phase runs a container's
    /// `docker logs` in a process group of its own, which the terminal's
    /// signals do not reach, so every signal of [`TAKEN`] cancels it.
    Follow,
}

/// Reports whether `signal`, caught by mxv while work of `kind` is open,
/// cancels that work.
pub(crate) const fn cancels(kind: Kind, signal: i32) -> bool {
    match kind {
        Kind::Build | Kind::Grouped | Kind::SandboxedCommand | Kind::Follow => {
            signal == SIGINT || signal == SIGHUP || signal == SIGQUIT || signal == SIGTERM
        }
        Kind::Task | Kind::Command => signal == SIGTERM,
    }
}

impl Kind {
    /// Returns the kind of this work when `own_group` says that phase runs
    /// it in a process group of its own: [`Kind::Grouped`] for a task or a
    /// command, and the kind itself otherwise.
    pub(crate) const fn in_own_group(self, own_group: bool) -> Self {
        match self {
            Self::Task | Self::Command if own_group => Self::Grouped,
            other @ (Self::Build
            | Self::Task
            | Self::Command
            | Self::Grouped
            | Self::SandboxedCommand
            | Self::Follow) => other,
        }
    }
}

/// The function that writes the usage line with `"interrupted": true`,
/// which `crumbkit_usage::start_under` gives when it installs the log.
static WRITE_LINE: OnceLock<fn()> = OnceLock::new();

/// Whether this module's thread takes `SIGINT`, which [`Hands`] reports to
/// crumbkit.
static LISTENS: AtomicBool = AtomicBool::new(false);

/// Whether mxv has handed the terminal to a child, which crumbkit reports
/// to [`Hands`]. It stays set until mxv ends.
static HELD: AtomicBool = AtomicBool::new(false);

/// The open work, or `None` while no work is open.
static OPEN: Mutex<Option<Open>> = Mutex::new(None);

/// Returns [`OPEN`], whose data stays usable after a panic.
fn open() -> MutexGuard<'static, Option<Open>> {
    // BASE-50: every write to OPEN is one step. It replaces or takes the
    // whole `Option`, or sets `heard` and then `cancelled_by` of the open
    // work, and the state between those two writes is the one that a signal
    // which cancels nothing leaves. A panic while the lock is held never
    // leaves the data half-changed, so recovering a poisoned lock is safe.
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The work that a [`Cancelling`] opened, and the signals that reached mxv
/// while it was open.
#[derive(Debug)]
struct Open {
    /// The kind of work.
    kind: Kind,
    /// The work's cancel flag.
    cancel: Cancel,
    /// The signal that cancelled the work, or `None`.
    cancelled_by: Option<i32>,
    /// Whether any signal reached mxv while the work was open.
    heard: bool,
}

impl Open {
    /// Returns open work of `kind` that `cancel` stops, which no signal
    /// has reached yet.
    fn new(kind: Kind, cancel: &Cancel) -> Self {
        Self {
            kind,
            cancel: cancel.clone(),
            cancelled_by: None,
            heard: false,
        }
    }
}

/// What the thread does with one signal.
#[derive(Debug)]
enum Act {
    /// Set the work's cancel flag, which takes a lock and so happens
    /// outside [`OPEN`]'s lock.
    Cancel(Cancel),
    /// End the children that the cancelled work still waits for, which lead
    /// process groups of their own, and then mxv as [`Act::End`] does.
    Insist(Cancel),
    /// Wait for the work, which the terminal signalled too.
    Wait,
    /// Write the usage line and end mxv as the signal ends a process.
    End,
}

/// Returns what the thread does with `signal` while `open` holds the open
/// work, and records the signal in it. With no work open, a `SIGINT` while
/// a child `held` the terminal is the child's.
fn act(open: &mut Option<Open>, held: bool, signal: i32) -> Act {
    let Some(open) = open else {
        return if held && signal == SIGINT {
            Act::Wait
        } else {
            Act::End
        };
    };
    open.heard = true;
    if !cancels(open.kind, signal) {
        return Act::Wait;
    }
    if open.cancelled_by.is_some() {
        return Act::Insist(open.cancel.clone());
    }
    open.cancelled_by = Some(signal);
    Act::Cancel(open.cancel.clone())
}

/// The observer that tells crumbkit that this module takes `SIGINT`, so a
/// hand-over installs no `SIGINT` handler of its own, and hears when mxv
/// hands the terminal to a child.
struct Hands;

impl crumbkit::events::Observer for Hands {
    fn handles_interrupt(&self) -> bool {
        LISTENS.load(Ordering::SeqCst)
    }

    fn handed_over(&self) {
        HELD.store(true, Ordering::SeqCst);
    }
}

/// The one [`Hands`] observer.
static HANDS: Hands = Hands;

/// Starts the usage log of this run and the thread that takes the signals
/// of [`TAKEN`] that mxv did not start out ignoring, and returns the guard
/// that writes the run's line when `main` returns.
///
/// When the thread cannot start, every signal keeps its default action and
/// ends mxv with no line, and no work is cancelled.
pub fn start_usage_log() -> crumbkit_usage::Log {
    let log = crumbkit_usage::start_under(|write| {
        // Only the first log's function is kept, and only one log starts.
        let _ = WRITE_LINE.set(write);
    });
    // A full set of observers leaves crumbkit unaware that mxv takes
    // `SIGINT`, which matters only to a crate that hands the terminal over,
    // and mxv uses none. It also leaves this module unaware that mxv handed
    // the terminal to a child, so a Ctrl-C then ends mxv with the child.
    let _ = crumbkit::events::observe(&HANDS);
    let taken: Vec<i32> = TAKEN
        .into_iter()
        .filter(|signal| !ignored(*signal))
        .collect();
    listen(taken);
    log
}

/// Runs `start`, which starts a child that takes the terminal and shares
/// mxv's process group, such as `caddy trust`, which asks for a password.
/// From then until mxv ends, a `SIGINT` with no work open is the child's,
/// and mxv waits for the child. crumbkit hears of the hand-over too.
pub(crate) fn handing_over<T>(start: impl FnOnce() -> T) -> T {
    HELD.store(true, Ordering::SeqCst);
    crumbkit::events::handed_over();
    start()
}

/// Starts the thread that takes `taken`, and returns once it listens.
fn listen(taken: Vec<i32>) {
    let (listening, listens) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("mxv-signals".to_owned())
        .spawn(move || {
            let signals = Signals::new(&taken).ok();
            if signals.is_some() && taken.contains(&SIGINT) {
                LISTENS.store(true, Ordering::SeqCst);
            }
            let _ = listening.send(());
            let Some(mut signals) = signals else {
                return;
            };
            for signal in signals.forever() {
                let decided = act(&mut open(), HELD.load(Ordering::SeqCst), signal);
                match decided {
                    Act::Cancel(cancel) => {
                        cancel.cancel();
                        waiting::tell(&cancel, signal);
                    }
                    Act::Insist(cancel) => {
                        cancel.insist();
                        end(signal);
                    }
                    Act::Wait => {}
                    Act::End => end(signal),
                }
            }
        });
    if spawned.is_ok() {
        // The thread sends once it listens, and a thread that ended early
        // drops the sender, which ends the wait too.
        let _ = listens.recv();
    }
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

/// Reports whether `signal` is set to be ignored. A signal whose setting
/// cannot be read counts as not ignored, which keeps mxv's handling of it.
fn ignored(signal: i32) -> bool {
    let mut current = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    #[expect(
        unsafe_code,
        reason = "only sigaction reads a signal's setting, and neither rustix nor signal-hook offers it (BASE-3)"
    )]
    // SAFETY: the new action is null, so the call changes nothing, and
    // `current` lives for the call and is zeroed, so reading it afterwards
    // reads initialised bytes whether or not the call succeeded.
    let (read, current) = unsafe {
        let read = libc::sigaction(signal, std::ptr::null(), current.as_mut_ptr());
        (read, current.assume_init())
    };
    read == 0 && current.sa_sigaction == libc::SIG_IGN
}

/// What reached mxv while work was open, which [`Cancelling::end`]
/// returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ended {
    /// The signal that cancelled the work, or `None`.
    pub(crate) cancelled_by: Option<i32>,
    /// Whether any signal reached mxv while the work was open.
    pub(crate) heard: bool,
}

/// Open work: while it lives, a signal that cancels its kind sets its
/// cancel flag in place of ending mxv. Only one is open at a time, and
/// opening another replaces it. Dropping it closes the work.
#[derive(Debug)]
pub(crate) struct Cancelling(());

impl Cancelling {
    /// Opens work of `kind` that `cancel` stops.
    pub(crate) fn open(kind: Kind, cancel: &Cancel) -> Self {
        *open() = Some(Open::new(kind, cancel));
        Self(())
    }

    /// Closes the work once it has ended, and returns what reached mxv
    /// meanwhile. When a `SIGTERM` cancelled work other than a build, or any
    /// signal cancelled a follow, it writes the usage line and ends mxv as
    /// that signal ends a process.
    pub(crate) fn end(self) -> Ended {
        let Some(closed) = open().take() else {
            return Ended {
                cancelled_by: None,
                heard: false,
            };
        };
        let ends = match closed.kind {
            Kind::Build => None,
            Kind::Follow => closed.cancelled_by,
            Kind::Task | Kind::Command | Kind::Grouped | Kind::SandboxedCommand => {
                closed.cancelled_by.filter(|signal| *signal == SIGTERM)
            }
        };
        if let Some(signal) = ends {
            end(signal);
        }
        Ended {
            cancelled_by: closed.cancelled_by,
            heard: closed.heard,
        }
    }
}

impl Drop for Cancelling {
    fn drop(&mut self) {
        *open() = None;
    }
}
