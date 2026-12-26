//! Starting the command of an `exec`, waiting for it and ending its group,
//! in the group or session that the caller's terminal allows.

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crumbkit_process::{Capture, Escalation, Input, RunError, RunOptions, Scope, Signal};

use super::finished::{ExecFinished, finished};
use super::output::{Joiner, Stream};
use super::request::ExecIo;
use crate::cancel::Cancel;

/// Where the command that [`run`] starts stands towards the caller's
/// session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    /// The command runs where its streams put it: in the caller's process
    /// group with [`ExecIo::Inherit`] when a terminal is among them, and in
    /// a group of its own otherwise.
    Caller,
    /// The command starts a session of its own, as the sandbox's launcher
    /// does, so it leads its own process group and has no controlling
    /// terminal.
    Own,
}

/// Reports whether a command with the streams `io` would hold a terminal.
pub(super) fn reaches_terminal(io: &ExecIo) -> bool {
    match io {
        ExecIo::Inherit { terminal } => *terminal || caller_has_terminal(),
        // Copied output goes through pipes and the input is the null
        // device, so no terminal reaches the command.
        ExecIo::Copied { .. } => false,
    }
}

/// Reports whether any of the caller's standard input, output and error is
/// a terminal. A sandboxed command that inherited one could read what the
/// user types into it, so `exec` checks the streams themselves rather than
/// trust the caller's flag.
fn caller_has_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/exec/child.rs asks whether the caller's standard streams are terminals, and reads and writes none of them"
    )]
    let streams = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    streams.0.is_terminal() || streams.1.is_terminal() || streams.2.is_terminal()
}

/// Reports whether the caller's session has a controlling terminal, which a
/// command that it starts can reach through `/dev/tty` even when none of
/// its standard streams is a terminal. Opening `/dev/tty` fails with
/// `ENXIO` in a session without one. The open neither reads nor writes the
/// terminal, and the descriptor closes at once.
fn caller_has_controlling_terminal() -> bool {
    use rustix::fs::{Mode, OFlags};
    rustix::fs::open(
        "/dev/tty",
        OFlags::RDONLY | OFlags::NOCTTY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .is_ok()
}

/// When [`run`] stops a command: the cancel flag, how long it waits after
/// `TERM` before `KILL`, and the deadline.
pub(crate) struct Stop<'a> {
    /// The flag that stops the command.
    pub(crate) cancel: &'a Cancel,
    /// How long the command has to exit after `TERM` before `KILL`.
    pub(crate) kill_wait: Duration,
    /// The time at which the command is stopped, or `None`.
    pub(crate) deadline: Option<Instant>,
}

/// What [`scope`] needs to know of the caller's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Terminals {
    /// Whether any of the caller's standard input, output and error is a
    /// terminal.
    pub(crate) stream: bool,
    /// Whether the caller's session has a controlling terminal.
    pub(crate) controlling: bool,
}

impl Terminals {
    /// Returns what the caller's own streams and session hold.
    fn caller() -> Self {
        Self {
            stream: caller_has_terminal(),
            controlling: caller_has_controlling_terminal(),
        }
    }
}

/// Returns the processes that [`run`] holds and signals for a command
/// whose session is `session` and whose streams are `io`. `terminals`
/// reports the caller's terminal, and is asked only for inherited streams.
///
/// A command that starts its own session, as the sandbox's launcher does,
/// gets [`Scope::Session`], because a process that leads a group cannot
/// start a session. A command that inherits a terminal, as a standard
/// stream or as the caller's controlling terminal, gets [`Scope::Child`]:
/// in a group of its own it would be in the terminal's background, and its
/// first read of the terminal, or its first change to it, would stop it
/// with `SIGTTIN` or `SIGTTOU`. Every other command gets [`Scope::Group`].
pub(crate) fn scope(session: Session, io: &ExecIo, terminals: impl FnOnce() -> Terminals) -> Scope {
    match (session, io) {
        (Session::Own, _) => Scope::Session,
        (Session::Caller, ExecIo::Inherit { terminal }) => {
            let found = terminals();
            if *terminal || found.stream || found.controlling {
                Scope::Child
            } else {
                Scope::Group
            }
        }
        (Session::Caller, ExecIo::Copied { .. }) => Scope::Group,
    }
}

/// Reports whether an unsandboxed command, or a container's `docker exec`,
/// that [`Phase::exec`](crate::Phase::exec) runs with
/// [`ExecIo::Inherit`] and `terminal` runs in a process group of its own.
/// It does when `terminal` is false, none of the caller's standard input,
/// output and error is a terminal, and the caller's session has no
/// controlling terminal, as under a service, an agent or a CI job.
///
/// No terminal signals such a group, so a signal that reaches the caller's
/// process group, such as a `SIGINT` that a supervisor sends to the
/// caller's group, does not reach the command. The caller should then set
/// the cancel flag on `SIGINT`, `SIGHUP` and `SIGQUIT` as well as on
/// `SIGTERM`. A sandboxed command always runs in a session of its own,
/// which [`Phase::exec_sandboxed`](crate::Phase::exec_sandboxed) reports.
#[must_use]
pub fn exec_runs_in_own_group(terminal: bool) -> bool {
    scope(
        Session::Caller,
        &ExecIo::Inherit { terminal },
        Terminals::caller,
    ) == Scope::Group
}

/// Runs `command` through `crumbkit_process::run` with `io` as its streams
/// in the scope that [`scope`] gives, and returns how it ended.
///
/// When the cancel flag of `stop` is set, or its deadline passes, the run
/// sends `TERM` to the processes of its scope, waits up to the kill wait
/// for the command to exit, and then sends `KILL`. Once the command has
/// exited, by itself or not, the run kills what is left of its group or
/// session group with `KILL`, with no `TERM` first, and waits for it, for
/// at most one second (`crumbkit_process::REAP_GRACE`). A command in the caller's process
/// group receives the signals alone, so processes that it started may
/// survive it. When the cancel flag is already set, `run` starts nothing,
/// and returns [`never_started`]'s end.
///
/// With [`ExecIo::Copied`], `run` gives the output function each stream's
/// whole lines as they arrive, and each stream's last line without an end,
/// with an end added, once the command has ended.
///
/// # Errors
///
/// Returns the error of starting the command, such as a program that does
/// not exist, of waiting for it or reading its output, and of an output
/// function that panicked. The command has been stopped and reaped then.
///
/// [`never_started`]: super::finished::never_started
pub(crate) fn run(
    command: Command,
    session: Session,
    io: ExecIo,
    stop: &Stop<'_>,
) -> Result<ExecFinished, RunError> {
    // no limit: a caller that gives no deadline runs its command until it
    // ends or `cancel` stops it; a caller that gives one sets it below.
    let mut options = RunOptions::new()
        .cancel(stop.cancel.runs())
        .escalation(Escalation::default().step(Signal::Terminate, stop.kill_wait))
        .scope(scope(session, &io, Terminals::caller))
        .report_survivors();
    if let Some(deadline) = stop.deadline {
        options = options.deadline(deadline);
    }
    let joiner = match io {
        ExecIo::Inherit { .. } => {
            options = options
                .stdin(Input::Inherit)
                .stdout(Capture::inherit())
                .stderr(Capture::inherit());
            None
        }
        ExecIo::Copied { output } => {
            let joiner = Arc::new(Joiner::new(output));
            let (out, err) = (Arc::clone(&joiner), Arc::clone(&joiner));
            options = options
                .stdin(Input::Null)
                .stdout(Capture::discard())
                .stderr(Capture::discard())
                .stdout_copy(move |chunk| out.add(Stream::Out, chunk))
                .stderr_copy(move |chunk| err.add(Stream::Err, chunk));
            Some(joiner)
        }
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the caller's command runs until it ends or `cancel` stops it, and crates/phase/src/engine/exec/child.rs starts the command of Phase::exec and waits for it (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options)?;
    // Every thread of the run has ended, so no chunk arrives after this.
    if let Some(joiner) = joiner {
        joiner.finish();
        if joiner.panicked() {
            return Err(RunError::Run(std::io::Error::other(
                "the function that receives the command's output panicked",
            )));
        }
    }
    Ok(finished(&ran))
}
