//! Writing a secret to the standard input of a `docker exec`, and running
//! the other secret scripts, whose output phase never reads.

#[cfg(test)]
use std::io;
#[cfg(test)]
use std::io::Write as _;
use std::process::{Command, ExitStatus};
use std::thread;
use std::time::Duration;

use crumbkit_process::{Input, Outcome, RunError, RunOptions, Scope, Zeroizing};

use super::DOCKER;
use super::answer::{run_cause, start_failure};
use crate::cancel::Cancel;
use crate::clock::deadline_in;
use crate::engine::container::ContainerError as Error;
use crate::engine::container::secrets::SecretBytes;
use crate::exit::exit_status;

/// How long the feeder of a secret pauses between two bytes, which a test
/// sets through [`FeedPause`] to catch the processes of a write while they
/// run. It is zero outside tests.
#[cfg(test)]
static FEED_PAUSE_MILLIS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The pause between two bytes of every secret's feed while a test holds
/// it, which ends when it is dropped, so no other write is slowed.
#[cfg(test)]
pub(crate) struct FeedPause;

#[cfg(test)]
impl FeedPause {
    /// Pauses `millis` milliseconds between two bytes of a feed until the
    /// returned value is dropped.
    pub(crate) fn set(millis: u64) -> Self {
        FEED_PAUSE_MILLIS.store(millis, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}

#[cfg(test)]
impl Drop for FeedPause {
    fn drop(&mut self) {
        FEED_PAUSE_MILLIS.store(0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Returns what a secret write's `docker` reads on its standard input:
/// `input`'s framed bytes, which crumbkit-process writes from a buffer that
/// it clears when the run's settings drop. In a test that holds a
/// `FeedPause`, it is instead the read end of a pipe that a thread writes
/// one byte at a time with that pause, returned with that thread, which
/// ends at its first write after every read end of the pipe has closed.
fn secret_input(input: &SecretBytes) -> (Input, Option<thread::JoinHandle<()>>) {
    #[cfg(test)]
    {
        let millis = FEED_PAUSE_MILLIS.load(std::sync::atomic::Ordering::Relaxed);
        if millis > 0
            && let Ok((reader, mut writer)) = io::pipe()
        {
            let bytes = input.framed().to_vec();
            let feeder = thread::spawn(move || {
                for byte in bytes {
                    if writer.write_all(&[byte]).is_err() {
                        return;
                    }
                    crate::clock::pause(Duration::from_millis(millis));
                }
            });
            let reader = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
            return (Input::File(std::sync::Arc::new(reader)), Some(feeder));
        }
    }
    (Input::Bytes(Zeroizing::new(input.framed().to_vec())), None)
}

/// Runs `docker <args>`, where `args` are a `docker exec --interactive`
/// that stages a secret, with `input`, the secret's framed bytes, on its
/// standard input, which it then closes, as [`secret_exec`] does.
///
/// # Errors
///
/// Returns the errors of [`secret_exec`].
pub(in crate::engine::container) fn write_secret(
    args: &[String],
    input: SecretBytes,
    environment: Option<&std::collections::BTreeMap<String, String>>,
    until: (Duration, &Cancel),
) -> Result<ExitStatus, Error> {
    secret_exec(args, Some(input), environment, "secret write", until)
}

/// Runs `docker <args>`, where `args` are a `docker exec` of one of the
/// secret scripts, with `input` on its standard input when there is one,
/// within the deadline of `until` or until its cancel flag is set, and
/// returns how it exited.
///
/// The standard output and the standard error of `docker` go to
/// `/dev/null`, and phase never reads them. A `docker exec` passes on
/// what the process inside the container writes, and that process, which
/// the container's image supplies as `/bin/sh`, receives the secret's
/// value. So the only fact that phase takes from the exec is its exit
/// status, and a failure's message is phase's own sentence about that
/// status.
///
/// crumbkit-process starts `docker` in a process group of its own
/// (`Scope::Group`), writes the framed secret to it from a buffer that it
/// overwrites with zeros when the run's settings drop, and kills what is
/// left of the group however the write ends. With `environment`, `docker`
/// receives those variables alone, which the host program chose, and
/// otherwise the host program's environment, as phase's other `docker`
/// commands do. No secret's value is in either. When the deadline passes
/// or the caller cancels, the run kills the group and reaps `docker`. Its
/// writer's next write to the closed pipe then fails with `EPIPE` and the
/// writer ends, because Rust's runtime ignores `SIGPIPE` in every program
/// it starts, so the write does not kill the host program.
///
/// # Errors
///
/// Returns [`Error::Missing`] when no `docker` program is on `PATH`,
/// [`Error::Cancelled`], and [`Error::Failed`] when the deadline passes or
/// phase cannot wait for `docker`.
pub(in crate::engine::container) fn secret_exec(
    args: &[String],
    input: Option<SecretBytes>,
    environment: Option<&std::collections::BTreeMap<String, String>>,
    operation: &'static str,
    until: (Duration, &Cancel),
) -> Result<ExitStatus, Error> {
    let (deadline, cancel) = until;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/container/command/secret_input.rs belongs to the module that runs docker (PROC-1)"
    )]
    let mut command = Command::new(DOCKER);
    if let Some(environment) = environment {
        command.env_clear().envs(environment);
    }
    command.args(args).env("LC_ALL", "C");
    let (stdin, feeder) = input.as_ref().map_or((Input::Null, None), secret_input);
    let options = RunOptions::new()
        .stdin(stdin)
        .scope(Scope::Group)
        .deadline(deadline_in(deadline))
        .cancel(cancel.runs());
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/container/command/secret_input.rs belongs to the module that runs docker (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    // The settings hold phase's copy of the framed secret, and a test's
    // feed pipe, so they drop before the feeder is joined.
    drop(options);
    drop(input);
    if let Some(feeder) = feeder {
        let _ = feeder.join();
    }
    let finished = match ran {
        Ok(finished) => finished,
        Err(RunError::Start(source)) => return Err(start_failure(operation, source)),
        Err(error) => {
            return Err(Error::unexpected(
                operation,
                None,
                format!("phase could not wait for docker: {}", run_cause(&error)),
            ));
        }
    };
    match finished.outcome() {
        Outcome::Ended(status) => Ok(exit_status(status)),
        Outcome::TimedOut => Err(Error::timed_out(
            operation,
            format!(
                "docker did not finish within {} seconds, so phase stopped it",
                deadline.as_secs()
            ),
        )),
        Outcome::Stopped(_) => Err(Error::Cancelled { operation }),
        _ => Err(Error::Cancelled { operation }),
    }
}
