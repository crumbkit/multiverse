//! The place on the machine that `mxv up` and `mxv restart` wait for before
//! they run a process's `build`: the `deadband` library's admission call,
//! behind the library's [`Admission`] trait.
//!
//! [`Deadband::admit`] installs mxv's signal handling only after the call
//! returns. The call cannot be cancelled, so until it returns Ctrl-C ends
//! mxv as it does for any command, and the closed connection takes the job
//! out of the daemon's queue. While the builds run, Ctrl-C, `SIGHUP` and
//! `SIGQUIT` set the cancel flag, phase ends the running build's process
//! group, and mxv exits with 128 plus the signal. Once the place ends those
//! signals end mxv as they did before.
//!
//! `up` and `restart` never lower mxv's priority with
//! `Admitted::lower_priority`, because the lowering lasts for the calling
//! process's life and passes to the servers that they go on to start. So a
//! build in the normal lane runs at normal priority. A helper process that
//! holds the place and runs the build would let the build alone be lowered.
//!
//! `mxv run` does lower its priority, through [`Deadband::for_task`],
//! because that process ends with its task. A task with `gate = false` asks
//! the daemon nothing. A task shares mxv's process group and the terminal
//! sends Ctrl-C to it directly, so a caught `SIGINT`, `SIGHUP` or `SIGQUIT`
//! sets no cancel flag for a task, as for an unsandboxed `mxv exec`, and
//! mxv waits for the task. A `SIGTERM` to mxv sets the task's cancel flag
//! through [`crate::signals`], which ends mxv once the place has ended.
//! `mxv exec` with no unit takes its place through the same call.
//!
//! When mxv itself runs inside a job that deadband granted, deadband's call
//! asks nothing and returns no variables. phase starts a build from an empty
//! environment, so the build then has neither the outer job's thread counts
//! nor `DEADBAND_HELD`, and it can use every core under the outer job's one
//! place. Passing those variables on from mxv's own environment would replace
//! this.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use deadband::admission::{Admitted, Asked as DeadbandAsked, admit};
use deadband::environment::Environment as DeadbandEnvironment;
use multiverse::phase::{Cancel, VariableName};
use multiverse::{Admission, Asked, Place};

use crate::environment::Environment;
use crate::signals::{Kind, TermWatch, cancels};

#[cfg(test)]
mod tests;

/// The most bytes of command text that mxv sends the daemon. deadband
/// 0.4's `admit` gives the daemon 2 seconds to take the request and send
/// its first answer, and starts the work without a place when it does not.
/// The cut keeps the request inside the socket's send buffer, which is
/// about 8 KiB on macOS, so writing the request never waits for a daemon
/// that has stopped reading. The cut shortens only what `deadband status`
/// shows.
const MOST_COMMAND_BYTES: usize = 4096;

/// The variable that makes mise run one task at a time, so a `mise run` in
/// a build cannot run several tasks in parallel under one place.
const MISE_JOBS: &str = "MISE_JOBS";

/// The signal number that means no signal has been caught.
const NONE_CAUGHT: i32 = 0;

/// Waits for a place through the `deadband` library.
pub(crate) struct Deadband {
    /// The variables of mxv's environment that deadband reads.
    variables: BTreeMap<String, OsString>,
    /// The number of the signal that interrupted the builds, or
    /// [`NONE_CAUGHT`].
    caught: Arc<AtomicI32>,
    /// Whether mxv asks the daemon for a place.
    asks: bool,
    /// Whether mxv lowers its own priority once it has a place.
    lowers: bool,
    /// The kind of work that holds the place, which says which caught
    /// signal sets the cancel flag.
    kind: Kind,
}

impl Deadband {
    /// Returns the admission that reads deadband's variables from
    /// `environment`.
    pub(crate) fn new(environment: &Environment) -> Self {
        Self {
            variables: environment.deadband_variables().clone(),
            caught: Arc::new(AtomicI32::new(NONE_CAUGHT)),
            asks: true,
            lowers: false,
            kind: Kind::Build,
        }
    }

    /// Returns the admission of one `mxv run` task, or of one `mxv exec`
    /// command with no unit, as `kind` says, which lowers mxv's priority
    /// once it has a place. When `gate` is false it asks the daemon nothing,
    /// so the task gets no job variables. Only a `SIGTERM` to mxv cancels a
    /// task, and no signal cancels a command; the terminal signals either
    /// itself.
    pub(crate) fn for_task(environment: &Environment, gate: bool, kind: Kind) -> Self {
        Self {
            asks: gate,
            lowers: true,
            kind,
            ..Self::new(environment)
        }
    }

    /// Returns the signal that interrupted the builds, or `None`.
    pub(crate) fn caught(&self) -> Option<i32> {
        match self.caught.load(Ordering::SeqCst) {
            NONE_CAUGHT => None,
            signal => Some(signal),
        }
    }
}

impl Admission for Deadband {
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place> {
        let admitted = self.asks.then(|| self.ask(asked));
        if self.lowers
            && let Some(admitted) = &admitted
        {
            admitted.lower_priority(&mut crate::notice);
        }
        let watch = TermWatch::start(self.kind, asked.cancel);
        let building = catch_interrupts(self.kind, asked.cancel.clone(), Arc::clone(&self.caught));
        Box::new(Held {
            admitted,
            building,
            watch,
        })
    }

    fn output(&self) -> Box<dyn Write + Send> {
        crate::stderr_writer()
    }
}

impl Deadband {
    /// Asks the daemon for the place that `asked` describes.
    fn ask(&self, asked: &Asked<'_>) -> Admitted {
        let read = |name: &str| self.variables.get(name).cloned();
        let environment = DeadbandEnvironment::read(read, Some(PathBuf::from(asked.cwd)));
        let socket = socket_path(&self.variables, deadband::probe::user_temp_dir);
        admit(
            &DeadbandAsked {
                socket: &socket,
                environment: &environment,
                cores: std::thread::available_parallelism().ok(),
                label: asked.label,
                command: cut(asked.command),
                workspace: Some(asked.workspace.as_str()),
                lane: None,
                // The daemon does not watch the job's process tree for
                // stuck jobs. Passing mxv's notices would turn that on.
                notices: None,
            },
            &mut crate::notice,
        )
    }
}

/// Returns the path of the daemon's socket for `variables`.
///
/// The launchd daemon listens in the per-user temporary directory whatever
/// `TMPDIR` a shell has, so that directory comes before `TMPDIR`.
/// `DEADBAND_SOCKET` and `DEADBAND_SOCKET_DIR` still win, and then
/// `user_directory` is not called. When none of those gives a directory,
/// the socket is `deadband/deadband.sock` in `XDG_RUNTIME_DIR`, and when
/// that is unset or empty it is in `/tmp/deadband-<uid>`.
fn socket_path(
    variables: &BTreeMap<String, OsString>,
    user_directory: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    deadband::socket::path_in_user_directory(|name| variables.get(name).cloned(), user_directory)
}

/// A place that the daemon granted, or that it could not be asked for.
struct Held {
    /// The lease, or `None` for a task that asks the daemon nothing.
    admitted: Option<Admitted>,
    /// Whether the builds still run, which tells the signal thread that
    /// a signal cancels them. It is `None` when mxv could not catch the
    /// signals.
    building: Option<Arc<AtomicBool>>,
    /// The watch through which a `SIGTERM` cancels a task, or `None` for
    /// work that `SIGTERM` does not cancel.
    watch: Option<TermWatch>,
}

impl Place for Held {
    fn variables(&self) -> Vec<(VariableName, String)> {
        self.admitted
            .as_ref()
            .map_or_else(Vec::new, |admitted| job_variables(admitted.variables()))
    }

    fn end(self: Box<Self>, exit_code: Option<i32>) {
        let Self {
            admitted,
            building,
            watch,
        } = *self;
        if let Some(building) = building {
            // In this order a `SIGINT` always has a handler: the signal
            // module's thread ends mxv once it has the signal back, and
            // until then this module's thread cancels.
            crumbkit::events::taken_back();
            building.store(false, Ordering::SeqCst);
        }
        if let Some(admitted) = admitted {
            admitted.end(exit_code);
        }
        // The watch ends after the place, so a task that `SIGTERM` ended
        // has freed its place before mxv ends.
        if let Some(watch) = watch {
            watch.end();
        }
    }
}

/// Returns `variables` as phase names them, with [`MISE_JOBS`] beside them.
fn job_variables(variables: &[(&'static str, String)]) -> Vec<(VariableName, String)> {
    variables
        .iter()
        .map(|(name, value)| (*name, value.clone()))
        .chain([(MISE_JOBS, "1".to_owned())])
        .filter_map(|(name, value)| Some((name.parse().ok()?, value)))
        .collect()
}

/// Returns the longest start of `command` that fits in
/// [`MOST_COMMAND_BYTES`] and ends on a character boundary.
fn cut(command: &str) -> &str {
    let mut end = command.len().min(MOST_COMMAND_BYTES);
    while !command.is_char_boundary(end) {
        end -= 1;
    }
    command.get(..end).unwrap_or_default()
}

/// Catches `SIGINT`, `SIGHUP` and `SIGQUIT` for the rest of mxv's run, and
/// tells crumbkit that a child holds the terminal, so the signal module's
/// thread stops ending mxv on `SIGINT`. Returns the flag that says the
/// work of `kind` runs, or `None` when the handlers cannot be installed,
/// which leaves a signal ending mxv and the work running on.
///
/// While the flag is set, each signal stores its number in `caught` and
/// sets `cancel` when [`cancels`] says that it cancels work of `kind`. Once
/// the flag is clear, a signal ends mxv as it would have without this
/// handler. The signal module's thread does that for `SIGINT`, so this
/// thread leaves `SIGINT` to it.
///
/// The signals are those of [`interrupts`], so a `SIGHUP` or `SIGQUIT` that
/// mxv started out ignoring stays ignored and `nohup mxv up` keeps working.
///
/// `SIGTERM` is not caught here. For a task, [`TermWatch`] cancels it. A
/// `SIGTERM` during a build ends mxv and frees the place, while the build's
/// process group runs on, uncounted by deadband, and the next `up` starts a
/// second build. Making [`cancels`] cancel a build on `SIGTERM`, with a
/// watch for each build's place, would replace this.
fn catch_interrupts(kind: Kind, cancel: Cancel, caught: Arc<AtomicI32>) -> Option<Arc<AtomicBool>> {
    use signal_hook::consts::SIGINT;
    use signal_hook::iterator::Signals;
    let mut signals = Signals::new(interrupts()).ok()?;
    let building = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&building);
    std::thread::Builder::new()
        .name("mxv-build-interrupts".to_owned())
        .spawn(move || {
            for signal in signals.forever() {
                if flag.load(Ordering::SeqCst) {
                    caught.store(signal, Ordering::SeqCst);
                    if cancels(kind, signal) {
                        cancel.cancel();
                    }
                } else if signal != SIGINT || !crumbkit::events::handles_interrupt() {
                    drop(signal_hook::low_level::emulate_default_handler(signal));
                }
            }
        })
        .ok()?;
    crumbkit::events::handed_over();
    Some(building)
}

/// Returns the signals that mxv catches while a child runs: `SIGINT`,
/// `SIGHUP` and `SIGQUIT`, without any that is set to be ignored. Installing
/// a handler would replace the ignored setting, so mxv leaves such a signal
/// alone, and it neither cancels the child nor ends mxv.
///
/// This misses `SIGINT`. A run started with `SIGINT` ignored still has its
/// build cancelled on `SIGINT`, because the signal module's handler is installed
/// first, so `SIGINT` no longer reads as ignored here. Reading the setting
/// in [`crate::signals::start_usage_log`], before its thread takes
/// `SIGINT`, would replace this.
pub(crate) fn interrupts() -> Vec<i32> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT};
    [SIGINT, SIGHUP, SIGQUIT]
        .into_iter()
        .filter(|signal| !ignored(*signal))
        .collect()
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
