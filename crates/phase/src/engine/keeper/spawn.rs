//! The engine's side of a keeper: [`spawn`] starts a keeper detached in a
//! group of its own, hands it its specification and environment, and waits
//! for its handshake. [`AppEnd`] reads the keeper's end line, which says
//! how the first start of the app ended. The module docs of
//! [`crate::engine::keeper`] state the program, arguments, environment,
//! streams, deadline and end.

use std::ffi::OsString;
use std::io::{self, BufReader, Read, Take, Write as _};
use std::path::PathBuf;
use std::process::{ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::Signal;

use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, deadline_in, now, pause};
use crate::engine::keeper::KeeperArgs;
use crate::engine::keeper::MOST_HANDSHAKE_BYTES;
use crate::engine::keeper::args::{APP, PROCESS, STATE_DIR, WORKSPACE};
use crate::engine::keeper::logfile::{diagnostic_log, open_append};
use crate::engine::keeper::spec::{EndLine, GO, HANDSHAKE_PREFIX, Handshake, KeeperSpec};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::printable::in_quotes;
use crate::record::process::{Processes, Start, System};
use crate::record::run::{Exit, HostProcess};

/// The program that runs a keeper, and the words of its hidden subcommand
/// that come before the keeper's arguments, such as `mxv` and `phase keep`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeeperCommand {
    /// The program's path.
    program: PathBuf,
    /// The words before the keeper's arguments.
    leading: Vec<OsString>,
}

impl KeeperCommand {
    /// Returns the command that runs `program` with `leading` before the
    /// keeper's arguments.
    pub(crate) const fn new(program: PathBuf, leading: Vec<OsString>) -> Self {
        Self { program, leading }
    }

    /// Returns the program's path.
    pub(crate) fn program(&self) -> &std::path::Path {
        &self.program
    }

    /// Returns the words before the keeper's arguments.
    pub(crate) fn leading(&self) -> &[OsString] {
        &self.leading
    }
}

/// What [`spawn`] needs to start one keeper.
pub(crate) struct Launch<'a> {
    /// The program that runs the keeper.
    pub(crate) command: &'a KeeperCommand,
    /// The keeper's arguments.
    pub(crate) args: &'a KeeperArgs,
    /// The keeper's specification.
    pub(crate) spec: &'a KeeperSpec,
    /// The process's resolved environment, which the keeper holds.
    pub(crate) environment: &'a dyn AppliedEnvironment,
    /// When the keeper must have started the app.
    pub(crate) deadline: Instant,
}

/// A keeper that started its app.
#[derive(Debug)]
pub(crate) struct Kept {
    /// The keeper, which leads its own group.
    pub(crate) keeper: HostProcess,
    /// The app, which leads its own group.
    pub(crate) app: HostProcess,
    /// The keeper's child handle, which the engine may drop to leave the
    /// keeper running, or poll to learn its exit. A keeper that a test's
    /// runner made up has none.
    #[expect(
        clippy::disallowed_types,
        reason = "no limit: the keeper runs for as long as it supervises its app, and crates/phase/src/engine/keeper/spawn.rs holds the keeper it started (PROC-1)"
    )]
    child: Option<std::process::Child>,
    /// The reader of the keeper's end line.
    pub(crate) end: AppEnd,
}

/// The keeper's standard output after its handshake line, as the engine
/// reads it: at most [`MOST_HANDSHAKE_BYTES`] bytes in all.
type KeeperOutput = BufReader<Take<ChildStdout>>;

/// The engine's reader of how the first start of a keeper's app ended,
/// which the keeper writes as its end line. Dropping it closes the
/// engine's end of the keeper's standard output, and the keeper's later
/// write fails and is ignored.
#[derive(Debug, Default)]
pub(crate) struct AppEnd(EndSource);

/// Where an [`AppEnd`] reads the end from.
#[derive(Debug, Default)]
enum EndSource {
    /// No keeper reports it, as for a keeper that a test's runner made up.
    #[default]
    Unreported,
    /// The keeper's standard output.
    Keeper(KeeperOutput),
    /// A test's runner gives this end.
    #[cfg(test)]
    Known(Exit),
}

impl AppEnd {
    /// Returns the end that a test's runner gives.
    #[cfg(test)]
    pub(crate) const fn known(exit: Exit) -> Self {
        Self(EndSource::Known(exit))
    }

    /// Waits until `deadline` for the keeper's end line, and returns how
    /// the app exited, or `None` when the line does not come by then,
    /// `cancel` is cancelled first, the keeper's output ends first, or the
    /// keeper could not read the exit.
    ///
    /// A thread reads the line, because a pipe gives no read with a
    /// deadline. When the wait ends first, the thread is left behind, and
    /// it ends once the keeper writes its end line or exits, so the
    /// keeper's life bounds it.
    pub(crate) fn wait(self, deadline: Instant, cancel: &Cancel) -> Option<Exit> {
        let mut output = match self.0 {
            EndSource::Unreported => return None,
            #[cfg(test)]
            EndSource::Known(exit) => return Some(exit),
            EndSource::Keeper(output) => output,
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(read_end(&mut output));
        });
        // A cancel gives no event, so the wait looks at it between slices
        // of the poll interval (BASE-11).
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            let left = deadline.saturating_duration_since(now());
            if left.is_zero() {
                return None;
            }
            match receiver.recv_timeout(left.min(POLL_INTERVAL)) {
                Ok(exit) => return exit,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// Reads lines from the keeper's `output` until its end line, and returns
/// the exit it holds, or `None` when the output ends, cannot be read, or
/// the end line holds no exit.
fn read_end(output: &mut impl io::BufRead) -> Option<Exit> {
    let mut line = String::new();
    loop {
        line.clear();
        if output.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Some(json) = line.trim_end().strip_prefix(HANDSHAKE_PREFIX)
            && let Ok(end) = serde_json::from_str::<EndLine>(json)
        {
            return end.ended.exit;
        }
    }
}

impl Kept {
    /// Returns a started keeper and app that no child handle backs, as a
    /// test's runner reports them.
    #[cfg(test)]
    pub(crate) const fn detached(keeper: HostProcess, app: HostProcess) -> Self {
        Self {
            keeper,
            app,
            child: None,
            end: AppEnd(EndSource::Unreported),
        }
    }

    /// Returns this keeper with `end` as the reader of its app's end.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ending(self, end: AppEnd) -> Self {
        Self { end, ..self }
    }

    /// Returns the keeper, the app and the reader of the app's end, and
    /// drops the child handle, which leaves the keeper running without
    /// phase as its waiting parent.
    pub(crate) fn detach(self) -> (HostProcess, HostProcess, AppEnd) {
        let Self {
            keeper,
            app,
            child,
            end,
        } = self;
        drop(child);
        (keeper, app, end)
    }

    /// Returns the keeper's exit status once it has exited, reaping it, or
    /// `None` while it runs or when no child handle backs it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the engine drops the handle to leave the keeper running, and only tests poll the keeper's exit"
        )
    )]
    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }
}

/// Why [`spawn`] returned no keeper.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The engine's record of the keeper failed, so the keeper was killed
    /// before it started an app.
    Recording(Box<PhaseError>),
    /// The keeper did not start the app.
    Keeper {
        /// Why.
        error: Box<PhaseError>,
        /// The app that the keeper reported as spawned before the keeper
        /// was ended, or `None` when it reported none. That app may still
        /// run, and the engine stops it by its identity.
        abandoned: Option<HostProcess>,
    },
}

impl From<PhaseError> for Failed {
    fn from(error: PhaseError) -> Self {
        Self::Keeper {
            error: Box::new(error),
            abandoned: None,
        }
    }
}

impl Failed {
    /// Returns the error that the failure reports.
    #[cfg(test)]
    pub(crate) fn into_error(self) -> PhaseError {
        match self {
            Self::Recording(error) | Self::Keeper { error, .. } => *error,
        }
    }
}

/// What the keeper's output says to the engine's waiting thread.
enum Heard {
    /// The keeper's `Spawned` line.
    Spawned(HostProcess),
    /// The line that ends the handshake, or why none could be read, and
    /// the output after it.
    Done(io::Result<Option<Handshake>>, KeeperOutput),
}

/// How long to wait for the end of a keeper's output once the keeper is gone.
const DRAIN: Duration = Duration::from_secs(2);

/// The engine's step between handing the keeper its specification and
/// telling it to start the app, which records the keeper in the run
/// record.
pub(crate) type BeforeGo<'a> = &'a mut dyn FnMut(&HostProcess) -> Result<(), PhaseError>;

/// Starts the keeper that `launch` describes, calls `before_go` with the
/// keeper's process, tells the keeper to start the app, and waits for its
/// handshake until the deadline.
///
/// The keeper starts no app until it reads `go`, which comes after
/// `before_go` returns. A keeper whose input closes first starts none.
///
/// # Errors
///
/// Returns [`Failed::Recording`] with the error of `before_go`, and
/// [`Failed::Keeper`] with [`PhaseError::KeeperUnstartable`] when the
/// keeper cannot start, refuses its specification, or gives no readable
/// handshake before the deadline, and with
/// [`PhaseError::ProcessUnstartable`] when the keeper reports that the app
/// cannot start. In each case the keeper is gone and reaped. A keeper whose
/// handshake is missing or unreadable may have started the app, so it
/// first receives `TERM`, which makes it stop the app, and `KILL` only
/// after the app's grace and kill wait. The failure names the app when the
/// keeper reported it as spawned.
pub(crate) fn spawn(launch: &Launch<'_>, before_go: BeforeGo<'_>) -> Result<Kept, Failed> {
    let args = launch.args;
    let keeper_failed = |reason: String| PhaseError::KeeperUnstartable {
        app: args.app().clone(),
        process: args.process().clone(),
        reason,
    };
    let mut spec = launch.spec.clone();
    spec.resolved = launch.environment.names();
    let mut spec = serde_json::to_vec(&spec)
        .map_err(|error| keeper_failed(format!("the specification cannot be written: {error}")))?;
    spec.push(b'\n');
    let diagnostics = diagnostic_log(&launch.spec.log, args.app(), args.process());
    let stderr = open_append(&diagnostics).map_err(|error| {
        keeper_failed(format!(
            "the keeper's diagnostic log {} cannot be opened: {error}",
            in_quotes(&diagnostics.display())
        ))
    })?;
    let mut command = keeper_command(launch, stderr.into());
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the keeper runs for as long as it supervises its app, and crates/phase/src/engine/keeper/spawn.rs starts keepers and waits for a handshake only until the launch's deadline (PROC-1)"
    )]
    let spawned = command.spawn();
    let mut child =
        spawned.map_err(|error| keeper_failed(format!("the keeper cannot start: {error}")))?;
    let pid = child.id();
    let started = System.start_time(pid);
    let boot_id = System.boot_id();
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        kill(&mut child);
        return Err(keeper_failed("the keeper has no standard streams".to_owned()).into());
    };
    let keeper = match (started, boot_id) {
        (Ok(Start::At(started_at_us)), Ok(boot_id)) => HostProcess {
            pid,
            started_at_us,
            group: pid,
            boot_id,
        },
        _ => {
            // The keeper has no `go`, so it has started no app.
            kill(&mut child);
            return Err(
                keeper_failed(format!("the start time of the keeper {pid} is unreadable")).into(),
            );
        }
    };
    // A thread writes the specification, because a keeper that never reads
    // it would block the write for good. The same thread writes `go` once
    // the engine sends it, and closes the input when the engine drops the
    // sender instead, which makes the keeper start nothing.
    let (go, told) = mpsc::channel::<()>();
    thread::spawn(move || {
        // A keeper that ended before reading gives EPIPE here, and its
        // handshake or its missing handshake says why.
        if stdin.write_all(&spec).is_ok() && told.recv().is_ok() {
            let _ = stdin.write_all(format!("{GO}\n").as_bytes());
        }
    });
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut output = BufReader::new(stdout.take(MOST_HANDSHAKE_BYTES));
        loop {
            match read_handshake_from(&mut output) {
                Ok(Some(Handshake::Spawned(app))) => {
                    if sender.send(Heard::Spawned(app)).is_err() {
                        return;
                    }
                }
                heard => {
                    let _ = sender.send(Heard::Done(heard, output));
                    return;
                }
            }
        }
    });
    if let Err(error) = before_go(&keeper) {
        drop(go);
        kill(&mut child);
        return Err(Failed::Recording(Box::new(error)));
    }
    let _ = go.send(());
    let mut app = None;
    let heard = loop {
        match receiver.recv_timeout(launch.deadline.saturating_duration_since(now())) {
            Ok(Heard::Spawned(spawned)) => app = Some(spawned),
            Ok(Heard::Done(handshake, output)) => break Some((handshake, output)),
            Err(_) => break None,
        }
    };
    // A keeper may write its `Spawned` line while the engine ends it, so
    // the line is read again once the keeper is gone and its output has
    // ended. The app does not hold the keeper's output open.
    let abandoned = |error: PhaseError, mut app: Option<HostProcess>| {
        while let Ok(Heard::Spawned(spawned)) = receiver.recv_timeout(DRAIN) {
            app = Some(spawned);
        }
        Failed::Keeper {
            error: Box::new(error),
            abandoned: app,
        }
    };
    match heard {
        Some((Ok(Some(Handshake::Started(started))), output)) if started.keeper_group == pid => {
            Ok(Kept {
                keeper,
                app: started.app,
                child: Some(child),
                end: AppEnd(EndSource::Keeper(output)),
            })
        }
        Some((Ok(Some(Handshake::Started(started))), _)) => {
            end(&mut child, launch.spec);
            Err(abandoned(
                keeper_failed(format!(
                    "the keeper {pid} reports the group {}, which is not its own",
                    started.keeper_group
                )),
                app,
            ))
        }
        Some((Ok(Some(Handshake::Unstartable(reason))), _)) => {
            kill(&mut child);
            Err(PhaseError::ProcessUnstartable {
                app: args.app().clone(),
                process: args.process().clone(),
                reason,
            }
            .into())
        }
        Some((Ok(Some(Handshake::Refused(reason))), _)) => {
            kill(&mut child);
            Err(keeper_failed(format!("the keeper refused its specification: {reason}")).into())
        }
        Some((Ok(Some(Handshake::Spawned(_)) | None), _)) => {
            let status = kill(&mut child);
            Err(abandoned(
                keeper_failed(format!(
                    "the keeper ended without a handshake, with {status}"
                )),
                app,
            ))
        }
        Some((Err(error), _)) => {
            end(&mut child, launch.spec);
            Err(abandoned(
                keeper_failed(format!("the keeper's handshake cannot be read: {error}")),
                app,
            ))
        }
        None => {
            end(&mut child, launch.spec);
            Err(abandoned(
                keeper_failed("the keeper gave no handshake before the deadline".to_owned()),
                app,
            ))
        }
    }
}

/// Returns the keeper's command, with `stderr` as its standard error. Its
/// environment holds the specification's inherited variables, `PATH` and
/// `HOME`, and the resolved environment, which overrides them.
fn keeper_command(launch: &Launch<'_>, stderr: Stdio) -> Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/keeper/spawn.rs starts keepers (PROC-1)"
    )]
    let mut command = Command::new(&launch.command.program);
    command
        .args(&launch.command.leading)
        .args(command_line(launch.args))
        .env_clear()
        .envs(&launch.spec.inherited)
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr);
    launch.environment.apply(&mut command);
    command
}

/// Ends a keeper that may have started its app: it sends the keeper `TERM`,
/// waits the app's grace and kill wait for the keeper to stop the app and
/// exit, and then kills the keeper. A keeper whose start of the app takes
/// longer than that wait is killed before it can stop the app, which then
/// runs on with no keeper. The failure that [`spawn`] returns names such
/// an app when the keeper reported it, so the engine stops it.
#[expect(
    clippy::disallowed_types,
    reason = "own limit: this waits for the app's grace and kill wait and then kills the keeper, which crates/phase/src/engine/keeper/spawn.rs started (PROC-1)"
)]
fn end(child: &mut std::process::Child, spec: &KeeperSpec) {
    if let Some(keeper) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(keeper, Signal::TERM);
    }
    let deadline = deadline_in(spec.stop.grace.saturating_add(spec.kill_wait));
    while now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        pause(POLL_INTERVAL);
    }
    kill(child);
}

/// Sends `KILL` to the keeper and to its group, reaps it, and describes
/// how it ended. The keeper may not have called `setsid` yet, and then it
/// still belongs to the engine's group, so it is signalled alone too.
#[expect(
    clippy::disallowed_types,
    reason = "own limit: this sends KILL to the keeper, which crates/phase/src/engine/keeper/spawn.rs started, before it waits for it (PROC-1)"
)]
fn kill(child: &mut std::process::Child) -> String {
    if let Some(keeper) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(keeper, Signal::KILL);
        let _ = rustix::process::kill_process_group(keeper, Signal::KILL);
    }
    child.wait().map_or_else(
        |error| format!("an unreadable status: {error}"),
        |status| status.to_string(),
    )
}

/// Returns the keeper's arguments as its command line holds them, which
/// [`KeeperArgs::parse`] reads back.
pub(crate) fn command_line(args: &KeeperArgs) -> Vec<OsString> {
    vec![
        WORKSPACE.into(),
        args.workspace().as_str().into(),
        APP.into(),
        args.app().as_str().into(),
        PROCESS.into(),
        args.process().as_str().into(),
        STATE_DIR.into(),
        args.state_dir().as_os_str().to_owned(),
    ]
}

/// Reads lines from `input` until the handshake line, reading at most
/// [`MOST_HANDSHAKE_BYTES`] bytes, and returns the handshake, or `None`
/// when the input ends or the limit is reached first.
///
/// # Errors
///
/// Returns the error of a read that fails.
#[cfg(test)]
pub(crate) fn read_handshake(input: impl Read) -> io::Result<Option<Handshake>> {
    read_handshake_from(&mut BufReader::new(input.take(MOST_HANDSHAKE_BYTES)))
}

/// Reads lines from `reader` until the handshake line, and returns the
/// handshake, or `None` when the input ends first. It leaves the lines
/// after the handshake in `reader`, where the keeper's end line follows.
///
/// # Errors
///
/// Returns the error of a read that fails.
fn read_handshake_from(reader: &mut impl io::BufRead) -> io::Result<Option<Handshake>> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if let Some(json) = line.trim_end().strip_prefix(HANDSHAKE_PREFIX) {
            return serde_json::from_str(json)
                .map(Some)
                .map_err(io::Error::other);
        }
    }
}
