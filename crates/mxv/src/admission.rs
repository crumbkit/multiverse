//! The place on the machine that `mxv up` and `mxv restart` wait for before
//! they run a process's `build`: the `deadband` library's admission call,
//! behind the library's [`Admission`] trait.
//!
//! [`Deadband::admit`] opens a [`Cancelling`] of mxv's signal module only
//! after the call returns. The call cannot be cancelled, so until it
//! returns Ctrl-C ends mxv as it does for any command, and the closed
//! connection takes the job out of the daemon's queue. For a build the
//! guard stays open after the place ends, until `up` has started the
//! units, so Ctrl-C, `SIGHUP`, `SIGQUIT` or `SIGTERM` during a build or a
//! readiness wait sets the cancel flag, phase ends the running build's
//! process group or stops what `up` started, and mxv exits with 128 plus
//! the signal.
//!
//! `up` and `restart` never lower mxv's priority with
//! `Admitted::lower_priority`, because the lowering lasts for the calling
//! process's life and passes to the servers that they go on to start. So a
//! build in the normal lane runs at normal priority. A helper process that
//! holds the place and runs the build would let the build alone be lowered.
//!
//! When every build of a command sets `gate = false`, or the command line
//! says `--now`, mxv asks the daemon nothing and opens the same
//! [`Cancelling`] at once. The builds then get no thread counts. They run one
//! after another, so at most one of them uses every core at a time.
//!
//! Work under `--now` gets `DEADBAND_HELD=1`, also where it sets
//! `gate = false`, so a `deadband run`, a `mxv run` or a `mxv exec` inside it
//! starts at once too. Work that sets `gate = false` without `--now` gets no
//! job variables, so a `deadband run` inside it asks for its own place.
//!
//! `mxv run` does lower its priority, through [`Deadband::for_task`],
//! because that process ends with its task. A task with `gate = false`,
//! and any task under `--now`, asks the daemon nothing. A task with a
//! terminal shares mxv's process group and the terminal sends Ctrl-C to
//! it directly, so a caught `SIGINT`, `SIGHUP` or `SIGQUIT` sets no
//! cancel flag for it, as for an unsandboxed `mxv exec` with a terminal,
//! and mxv waits for the task. A task without a terminal runs in a
//! process group of its own, so each of the three sets its cancel flag,
//! as [`Kind::Grouped`] says. A `SIGTERM` to mxv sets the cancel flag of
//! either, and mxv ends as `SIGTERM` ends it once the place has ended.
//! `mxv exec` with no unit takes its place through the same call.
//!
//! When mxv itself runs inside a job that deadband granted, deadband's call
//! asks nothing and returns no variables. phase starts a build from an empty
//! environment, so the build then has neither the outer job's thread counts
//! nor `DEADBAND_HELD`, and it can use every core under the outer job's one
//! place. Passing those variables on from mxv's own environment would replace
//! this.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use deadband::admission::{Admitted, Asked as DeadbandAsked, admit};
use deadband::environment::{Environment as DeadbandEnvironment, HELD};
use multiverse::phase::{Cancel, VariableName};
use multiverse::{Admission, Asked, BeforeBuilds, Place};

use crate::environment::Environment;
use crate::signals::{Cancelling, Kind};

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

/// How deadband's library starts the line that says a job waits. It gives
/// the line as text alone, and no other line that it reports starts so.
const WAITS: &str = "the job waits ";

/// Whether work asks the daemon for a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    /// The work waits for a place.
    Asks,
    /// The manifest sets `gate = false`, so the work asks nothing.
    Off,
    /// The command line says `--now`, so the work asks nothing, and neither
    /// does a command that it runs directly. A `mxv run` or a `mxv exec`
    /// inside it does not pass `DEADBAND_HELD` on, so a `deadband run` inside
    /// the job of that one asks.
    Now,
}

impl Gate {
    /// Returns the gate of work whose manifest sets `gate`, under `--now` when
    /// `now` is set.
    pub(crate) const fn of(gate: bool, now: bool) -> Self {
        match (now, gate) {
            (true, _) => Self::Now,
            (false, true) => Self::Asks,
            (false, false) => Self::Off,
        }
    }
}

/// Waits for a place through the `deadband` library.
pub(crate) struct Deadband {
    /// The variables of mxv's environment that deadband reads.
    variables: BTreeMap<String, OsString>,
    /// The open work of the builds, which stays open after their place
    /// ends, until [`Deadband::interrupted`] closes it.
    building: Option<Cancelling>,
    /// Whether a signal reached mxv while a task held its place.
    heard: Arc<AtomicBool>,
    /// Whether mxv asks the daemon for a place.
    gate: Gate,
    /// Whether mxv lowers its own priority once it has a place.
    lowers: bool,
    /// The kind of work that holds the place, which says which caught
    /// signal sets the cancel flag.
    kind: Kind,
    /// Whether the builds are of `mxv restart`, which the lines before them
    /// say.
    restart: bool,
    /// Where `--now` goes on the command line, which the line of a waiting
    /// job says, or nothing when it may stand anywhere among the flags.
    now_goes: &'static str,
}

impl Deadband {
    /// Returns the admission that reads deadband's variables from
    /// `environment`.
    pub(crate) fn new(environment: &Environment) -> Self {
        Self {
            variables: environment.deadband_variables().clone(),
            building: None,
            heard: Arc::new(AtomicBool::new(false)),
            gate: Gate::Asks,
            lowers: false,
            kind: Kind::Build,
            restart: false,
            now_goes: "",
        }
    }

    /// Returns the admission of [`Deadband::new`] for the builds of
    /// `mxv restart` when `restart` is set.
    pub(crate) const fn restarting(mut self, restart: bool) -> Self {
        self.restart = restart;
        self
    }

    /// Returns the admission of [`Deadband::new`], which asks the daemon for a
    /// place as `gate` says.
    pub(crate) const fn gated(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    /// Returns the admission of one `mxv run` task, or of one `mxv exec`
    /// command with no unit, as `kind` says, which lowers mxv's priority
    /// once it has a place, which it asks for as `gate` says. Only a `SIGTERM` to mxv cancels a
    /// task or a command with a terminal, because the terminal signals
    /// either itself, and every signal that mxv takes cancels one in a
    /// process group of its own, which `own_group` tells, as
    /// [`Kind::Grouped`] says.
    pub(crate) fn for_task(
        environment: &Environment,
        gate: Gate,
        kind: Kind,
        own_group: bool,
    ) -> Self {
        Self {
            gate,
            lowers: true,
            kind: kind.in_own_group(own_group),
            // Every word after the task's name, or after the `--` of
            // `mxv exec`, belongs to the work.
            now_goes: if kind == Kind::Task {
                " before the task's name"
            } else {
                " before `--`"
            },
            ..Self::new(environment)
        }
    }

    /// Keeps `cancel` set by the signals that cancel a build until
    /// [`Deadband::interrupted`], when no build opened that already, so a
    /// signal while `up` waits for its units stops what `up` started.
    pub(crate) fn cancel_until_started(&mut self, cancel: &Cancel) {
        if self.building.is_none() {
            self.building = Some(Cancelling::open(Kind::Build, cancel));
        }
    }

    /// Closes the builds' work, and returns the signal that cancelled it,
    /// or `None`.
    pub(crate) fn interrupted(&mut self) -> Option<i32> {
        self.building.take()?.end().cancelled_by
    }

    /// Reports whether a signal reached mxv while a task held its place.
    pub(crate) fn heard(&self) -> bool {
        self.heard.load(Ordering::SeqCst)
    }
}

impl Admission for Deadband {
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place> {
        let admitted = (self.gate == Gate::Asks && asked.needs_place).then(|| self.ask(asked));
        if self.lowers
            && let Some(admitted) = &admitted
        {
            admitted.lower_priority(&mut crate::notice);
        }
        let cancelling = Cancelling::open(self.kind, asked.cancel);
        let task = if self.kind == Kind::Build {
            self.building = Some(cancelling);
            None
        } else {
            Some((cancelling, Arc::clone(&self.heard)))
        };
        Box::new(Held {
            admitted,
            now: self.gate == Gate::Now,
            task,
        })
    }

    fn output(&self) -> Box<dyn Write + Send> {
        crate::stderr_writer()
    }

    fn before_builds(&mut self, told: &BeforeBuilds<'_>, builds: bool) {
        crate::processes::before_builds::tell(told, builds, self.restart);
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
            &mut |line| crate::notice(&told(line, self.now_goes)),
        )
    }
}

/// Returns `line`, which deadband's library reports. The line of a job that
/// waits also says how to skip the wait, with where `--now` goes as
/// `now_goes` gives it.
fn told<'a>(line: &'a str, now_goes: &str) -> Cow<'a, str> {
    if line.starts_with(WAITS) {
        Cow::Owned(format!(
            "{line}; stop mxv with Ctrl-C and run it again with --now{now_goes} to skip the wait"
        ))
    } else {
        Cow::Borrowed(line)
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
    /// The lease, or `None` for work that asks the daemon nothing.
    admitted: Option<Admitted>,
    /// Whether the work runs under `--now`.
    now: bool,
    /// The open work of a task or a command, with the flag that says
    /// whether a signal reached mxv while it ran, or `None` for builds,
    /// whose work [`Deadband`] keeps open.
    task: Option<(Cancelling, Arc<AtomicBool>)>,
}

impl Place for Held {
    fn variables(&self) -> Vec<(VariableName, String)> {
        if self.now {
            let held = HELD.parse().ok().map(|name| (name, "1".to_owned()));
            return held.into_iter().collect();
        }
        self.admitted
            .as_ref()
            .map_or_else(Vec::new, |admitted| job_variables(admitted.variables()))
    }

    fn end(self: Box<Self>, exit_code: Option<i32>) {
        let Self { admitted, task, .. } = *self;
        if let Some(admitted) = admitted {
            admitted.end(exit_code);
        }
        // The work closes after the place, so a task that `SIGTERM` ended
        // has freed its place before mxv ends.
        if let Some((cancelling, heard)) = task {
            heard.store(cancelling.end().heard, Ordering::SeqCst);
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
