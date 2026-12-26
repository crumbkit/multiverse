//! Running the `docker` program: the one place in phase that starts it and
//! waits for it, with a deadline.
//!
//! `child_env` holds the variables that a docker child gets, `secret_input`
//! writes a secret to a `docker exec`, `answer` reads what docker said when
//! a command failed, and `stream` passes on the lines of a command that
//! runs on.

use std::ffi::OsStr;
use std::io;
use std::process::Command;
#[cfg(test)]
use std::process::ExitStatus;
use std::time::Duration;

use crumbkit_process::{Capture, Input, Outcome, OverLimit, RunOptions, Scope, Zeroizing};

use crate::cancel::Cancel;
use crate::clock::deadline_in;
use crate::engine::container::ContainerError as Error;
use crate::engine::container::compose::ComposeEnv;
use crate::engine::container::names::ContainerId;
use crate::engine::probe::{CommandEnd, ProbeExec, run_bounded};
use crate::exit::exit_status;

mod answer;
mod child_env;
mod secret_input;
mod stream;

pub(crate) use self::answer::message;
#[cfg(test)]
pub(super) use self::answer::says_missing;
pub(super) use self::answer::{DAEMON_ANSWER, Finished, compose_docker_line};
use self::answer::{docker_line, run_failure, timed_out};
pub(crate) use self::child_env::{ChildEnv, Referenced};
#[cfg(test)]
pub(crate) use self::secret_input::FeedPause;
pub(super) use self::secret_input::{secret_exec, write_secret};
pub(crate) use self::stream::{Watch, stream_with_ticks};

/// The program that this backend runs.
pub(crate) const DOCKER: &str = "docker";

/// The deadline of every other docker command, apart from `docker stop`,
/// whose deadline is its grace plus this.
pub(crate) const DOCKER_DEADLINE: Duration = Duration::from_secs(30);

/// How long a `docker compose up` may end by itself after the caller
/// cancelled, so that phase learns whether Docker made a container.
pub(super) const COMPOSE_PATIENCE: Duration = Duration::from_secs(5);

/// The most bytes of each output stream that a docker command keeps.
pub(super) const MOST_OUTPUT_BYTES: u64 = 1024 * 1024;

/// Runs `docker <args>` with `deadline` and the variables `env` on top of
/// the host program's own environment, and returns what it printed and how
/// it exited.
pub(super) fn run<I, S, E>(
    args: I,
    env: E,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
    E: ChildEnv,
{
    run_program(DOCKER.as_ref(), args, env, operation, deadline)
}

/// Runs `docker <args>` as [`run`] does, with `input` on its standard
/// input, such as a compose file that `docker compose --file -` reads.
/// Once `cancel` is set, `docker` may end by itself for at most
/// [`COMPOSE_PATIENCE`], and is stopped with [`Error::Cancelled`] after that.
/// It leads a process group of its own, so a Ctrl-C at the terminal does not
/// reach it, and a stop reaches the plugin that it started too.
pub(super) fn run_input<I, S, E>(
    args: I,
    env: E,
    input: Vec<u8>,
    operation: &'static str,
    deadline: Duration,
    cancel: &Cancel,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
    E: ChildEnv,
{
    run_full(
        DOCKER.as_ref(),
        args,
        env,
        Some(input),
        operation,
        Until {
            deadline,
            cancel: OnCancel::Within(cancel, COMPOSE_PATIENCE),
        },
    )
}

/// Runs `docker <args>` with `deadline` and no added variables, and stops
/// it with [`Error::Cancelled`] once `cancel` is set.
pub(super) fn run_until<I, S>(
    args: I,
    operation: &'static str,
    deadline: Duration,
    cancel: &Cancel,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_program_until(DOCKER.as_ref(), args, operation, deadline, cancel)
}

/// Runs `<program> <args>`, where `program` is the `docker` program, as
/// [`run_until`] does.
pub(super) fn run_program_until<I, S>(
    program: &OsStr,
    args: I,
    operation: &'static str,
    deadline: Duration,
    cancel: &Cancel,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_full(
        program,
        args,
        ComposeEnv,
        None,
        operation,
        Until {
            deadline,
            cancel: OnCancel::AtOnce(cancel),
        },
    )
}

/// How long a docker command may run: until its deadline passes, or until
/// its caller cancels.
struct Until<'a> {
    /// The time the command may take.
    deadline: Duration,
    /// What a cancel does to the command.
    cancel: OnCancel<'a>,
}

/// What a cancel of the caller does to a docker command.
enum OnCancel<'a> {
    /// Nothing: the command has no flag.
    Ignored,
    /// The flag stops the command at once.
    AtOnce(&'a Cancel),
    /// The command, which leads a process group of its own, may end by itself
    /// for this long after the flag is set, and is stopped then.
    Within(&'a Cancel, Duration),
}

/// Runs `<program> <args>`, where `program` is the `docker` program, as
/// [`run`] does.
pub(super) fn run_program<I, S, E>(
    program: &OsStr,
    args: I,
    env: E,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
    E: ChildEnv,
{
    run_full(
        program,
        args,
        env,
        None,
        operation,
        Until {
            deadline,
            cancel: OnCancel::Ignored,
        },
    )
}

/// Runs `<program> <args>` as [`run_program`] does, with `input` on its
/// standard input, or with no input when `input` is `None`, until `until`
/// ends it. It is the only place where `env`'s values leave their
/// [`ChildEnv`].
fn run_full<I, S, E>(
    program: &OsStr,
    args: I,
    env: E,
    input: Option<Vec<u8>>,
    operation: &'static str,
    until: Until<'_>,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
    E: ChildEnv,
{
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/container/command.rs is the module that runs docker (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(args).env("LC_ALL", "C");
    env.set_on(&mut command);
    let Until { deadline, cancel } = until;
    let most = usize::try_from(MOST_OUTPUT_BYTES).unwrap_or(usize::MAX);
    let kept = || Capture::whole(most).over(OverLimit::Sink);
    let scope = match cancel {
        OnCancel::Ignored | OnCancel::AtOnce(_) => Scope::Child,
        OnCancel::Within(..) => Scope::Group,
    };
    let options = RunOptions::new()
        .stdin(input.map_or(Input::Null, |input| Input::Bytes(Zeroizing::new(input))))
        .stdout(kept())
        .stderr(kept())
        .scope(scope)
        .deadline(deadline_in(deadline));
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/container/command.rs is the module that runs docker (PROC-1)"
    )]
    let run = |options: RunOptions| crumbkit_process::run(command, &options);
    let ran = match cancel {
        OnCancel::Ignored => run(options),
        OnCancel::AtOnce(cancel) => run(options.cancel(cancel.runs())),
        OnCancel::Within(cancel, patience) => {
            cancel.patiently(patience, |late| run(options.cancel(late)))
        }
    };
    let finished = ran.map_err(|error| run_failure(operation, deadline, error))?;
    let status = match finished.outcome() {
        Outcome::Ended(status) => exit_status(status),
        Outcome::TimedOut => return Err(timed_out(operation, deadline)),
        Outcome::Stopped(_) => return Err(Error::Cancelled { operation }),
        _ => return Err(Error::Cancelled { operation }),
    };
    let (stdout, stderr) = finished.into_output();
    Ok(Finished {
        status,
        stdout: String::from_utf8_lossy(stdout.bytes()).into_owned(),
        stderr: String::from_utf8_lossy(stderr.bytes()).into_owned(),
    })
}

/// Runs `docker <args>` with [`DOCKER_DEADLINE`] and no added variables.
pub(super) fn quick<I, S>(args: I, operation: &'static str) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    quick_with(DOCKER.as_ref(), args, operation)
}

/// Runs `<program> <args>`, where `program` is the `docker` program, as
/// [`quick`] does.
pub(super) fn quick_with<I, S>(
    program: &OsStr,
    args: I,
    operation: &'static str,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_program(program, args, ComposeEnv, operation, DOCKER_DEADLINE)
}

/// Checks that docker is installed and that its daemon answers.
///
/// # Errors
///
/// Returns [`Error::Missing`] when no `docker` program is on `PATH`,
/// and [`Error::Unavailable`] when the daemon does not answer.
pub(crate) fn check() -> Result<(), Error> {
    check_with(DOCKER.as_ref())
}

/// Checks that the `docker` program `program` runs and that its daemon
/// answers, as [`check`] does.
pub(super) fn check_with(program: &OsStr) -> Result<(), Error> {
    let finished = quick_with(
        program,
        ["version", "--format", "{{.Server.Version}}"],
        "version",
    )?;
    if finished.status.success() && !finished.stdout.trim().is_empty() {
        Ok(())
    } else {
        Err(Error::Unavailable {
            message: message(&finished.stderr),
            docker_line: docker_line(&finished.stderr),
        })
    }
}

/// Checks that docker's `compose` plugin is installed.
///
/// # Errors
///
/// Returns [`Error::ComposeMissing`] when `docker compose version`
/// fails, and [`Error::Missing`].
pub(crate) fn check_compose() -> Result<(), Error> {
    let finished = quick(["compose", "version"], "compose version")?;
    if finished.status.success() {
        Ok(())
    } else {
        Err(Error::ComposeMissing {
            message: message(&finished.stderr),
        })
    }
}

/// Runs a container process's probe commands inside its container with
/// `docker exec`, which gives the command the container's own environment.
/// When a command times out or is cancelled, phase kills the local
/// `docker` client, and the command inside the container may keep running.
#[derive(Debug)]
pub(crate) struct DockerExec {
    /// The container.
    pub(crate) id: ContainerId,
}

impl ProbeExec for DockerExec {
    fn exec(&self, run: &[String], timeout: Duration, cancel: &Cancel) -> io::Result<CommandEnd> {
        if run.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the probe's command is empty",
            ));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "crates/phase/src/engine/container/command.rs is the module that runs docker (PROC-1)"
        )]
        let mut command = Command::new(DOCKER);
        command
            .args(["exec", "--", self.id.as_str()])
            .args(run)
            .env("LC_ALL", "C");
        run_bounded(command, timeout, cancel)
    }
}

/// Runs `<program> <args>` as [`stream_with_ticks`] does without ticks,
/// until `cancel` is set when it is given, and passes each line to `line`
/// with whether it came from standard error.
#[cfg(test)]
fn stream_program<I, S>(
    program: &OsStr,
    args: I,
    operation: &'static str,
    (idle, cancel): (Option<Duration>, Option<&Cancel>),
    line: &mut dyn FnMut(bool, &str) -> std::ops::ControlFlow<()>,
) -> Result<Option<ExitStatus>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let watch = Watch {
        idle,
        tick: None,
        cancel,
    };
    stream_with_ticks(program, args, operation, watch, &mut |event| {
        event.map_or(std::ops::ControlFlow::Continue(()), |(is_stderr, text)| {
            line(is_stderr, text)
        })
    })
}

#[cfg(test)]
mod tests;
