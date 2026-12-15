//! The process table that mxv's `clean` and `reclaim` read, as phase reads
//! it, and the runner of the programs other than git that the library
//! starts: the check commands of a manifest's secrets, `gh` and `board`,
//! the `gh` and `aws` that print the value of a secret's source,
//! the version commands of the servers on the host's PATH, and the
//! `initdb`, `postgres` and `psql` of a workspace's postgres services
//! (PROC-1).

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

use crumbkit_process::{
    Capture, ChildFinished, Input, Outcome, OverLimit, RunError, RunOptions, Scope, Status,
    Zeroizing,
};
use phase::host::ProcessError;

use crate::clock;
use crate::error::Error;

/// Returns every process that has not ended, with its parent, its group,
/// its working directory and its resident memory, as phase reads them.
///
/// # Errors
///
/// Returns [`Error::ProcessTable`] when the process table cannot be read,
/// and [`Error::UnsupportedOs`] when this system's structs differ from
/// those phase reads.
pub fn process_table() -> Result<Vec<phase::host::TableEntry>, Error> {
    phase::host::process_table().map_err(process_error)
}

/// Returns mxv's error for `error`, a failure of phase's process table.
pub(crate) fn process_error(error: ProcessError) -> Error {
    match error {
        ProcessError::Unsupported {
            call,
            pid,
            written,
            expected,
            ..
        } => Error::UnsupportedOs {
            message: format!(
                "{call} for the process {pid} wrote {written} bytes, and mxv reads a struct of {expected}"
            ),
        },
        ProcessError::Table { .. } => Error::ProcessTable {
            message: error.to_string(),
        },
        _ => Error::ProcessTable {
            message: error.to_string(),
        },
    }
}

/// What a command of [`run_command`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ran {
    /// The command ended before its deadline.
    Exited {
        /// Whether it exited with 0.
        success: bool,
        /// What it wrote to standard output, which is empty unless the
        /// caller asked to keep it.
        stdout: Vec<u8>,
    },
    /// The program could not be started, such as one that is not installed.
    Unstartable,
    /// The command was still running at its deadline, and mxv killed it.
    TimedOut,
}

/// The most bytes of a command's standard output that [`run_command`] keeps.
const MOST_KEPT_BYTES: usize = 64 * 1024;

/// Runs `words`, a program and its arguments that no shell reads, in `dir`
/// with an empty standard input, and waits at most `deadline`. Its standard
/// error is discarded, and its standard output is discarded unless
/// `keep_stdout` is set, in which case the first 64 KiB are returned and
/// the rest is read into nothing.
///
/// The command stays in mxv's process group, so a Ctrl-C at the terminal
/// reaches it. When it misses its deadline, crumbkit-process kills it alone
/// and reaps it: a check such as `sh -c` that forked a helper leaves the
/// helper running, and a process group kill would stop it too. A helper
/// that holds standard output open holds mxv for at most
/// [`crumbkit_process::DRAIN_GRACE`] after the command exits.
///
/// This is the module that starts the programs other than git: the check
/// commands of a manifest's secrets, `gh` and `board` (PROC-1).
pub(crate) fn run_command(
    words: &[String],
    dir: &Path,
    deadline: Duration,
    keep_stdout: bool,
) -> Ran {
    run_command_in(words, dir, None, deadline, keep_stdout)
}

/// Runs `words` as [`run_command`] does, with mxv's own environment and
/// `PATH` replaced by `path`.
pub(crate) fn run_on_path(
    words: &[String],
    dir: &Path,
    path: &std::ffi::OsStr,
    deadline: Duration,
    keep_stdout: bool,
) -> Ran {
    let Some((program, arguments)) = words.split_first() else {
        return Ran::Unstartable;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(arguments).current_dir(dir).env("PATH", path);
    run_built(command, deadline, keep_stdout)
}

/// Runs `words` as [`run_command`] does, with only the variables of `env`
/// when it is `Some`, as phase gives a host process its environment, and
/// with mxv's own environment otherwise.
pub(crate) fn run_command_in(
    words: &[String],
    dir: &Path,
    env: Option<&[(String, String)]>,
    deadline: Duration,
    keep_stdout: bool,
) -> Ran {
    let Some((program, arguments)) = words.split_first() else {
        return Ran::Unstartable;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(arguments).current_dir(dir);
    if let Some(env) = env {
        command
            .env_clear()
            .envs(env.iter().map(|(name, value)| (name, value)));
    }
    run_built(command, deadline, keep_stdout)
}

/// Runs `command` as [`run_command`] describes, until `deadline`, keeping
/// the first 64 KiB of its standard output when `keep_stdout` is set.
fn run_built(command: Command, deadline: Duration, keep_stdout: bool) -> Ran {
    let stdout = if keep_stdout {
        Capture::from(Capture::whole(MOST_KEPT_BYTES).over(OverLimit::Sink))
    } else {
        Capture::discard()
    };
    let options = RunOptions::new()
        .stdout(stdout)
        .scope(Scope::Child)
        .deadline(deadline_in(deadline));
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    match ran {
        Ok(finished) => match ran_to_its_end(&finished) {
            Some(status) => Ran::Exited {
                success: status.success(),
                stdout: finished.into_output().0.into_bytes(),
            },
            None => Ran::TimedOut,
        },
        Err(RunError::Start(_)) => Ran::Unstartable,
        // crumbkit-process could not wait for the command or read it, and
        // has killed and reaped it, as a failed wait did before.
        Err(_) => Ran::TimedOut,
    }
}

/// What [`read_printed`] gave. It derives no `Debug`, because what the
/// program printed can be a secret.
pub(crate) enum Printed {
    /// The program exited with 0, and printed this on standard output,
    /// which is zeroed when it is dropped.
    Output(Zeroizing<Vec<u8>>),
    /// The program exited with another code or a signal, printed more
    /// than [`MOST_KEPT_BYTES`], or could not be waited for or read.
    Failed,
    /// The program could not be started.
    Unstartable,
    /// The program was still running at its deadline, and mxv killed it
    /// and every process it started.
    TimedOut,
}

/// Runs `program` with `arguments`, which no shell reads, until `deadline`,
/// and returns what it printed on standard output, such as the token that
/// `gh auth token` prints. Its standard input is closed and its standard
/// error is discarded, so it can neither prompt nor print a value where a
/// person sees it. It runs in a process group of its own, which mxv kills
/// whole at the deadline, so a helper that it started cannot outlive it.
/// It receives only the variables of `env`, which
/// [`crate::phase_plan::CallerEnvironment::for_source_program`] returns:
/// the environment that mxv runs in, which the GitHub and AWS CLIs read
/// their configuration from, with a `PATH` of only absolute directories.
/// It runs in [`crate::host_binary::HOST_PROGRAM_DIR`], so nothing it
/// starts by name or by a relative path resolves into a repository.
pub(crate) fn read_printed(
    program: &Path,
    arguments: &[String],
    env: &[(String, OsString)],
    deadline: Instant,
) -> Printed {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .current_dir(crate::host_binary::HOST_PROGRAM_DIR);
    let options = RunOptions::new()
        .stdin(Input::Null)
        .stdout(Capture::whole(MOST_KEPT_BYTES).over(OverLimit::Sink))
        .stderr(Capture::discard())
        .scope(Scope::Group)
        .deadline(deadline);
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    match ran {
        Ok(finished) => match ran_to_its_end(&finished) {
            Some(status) if status.success() => {
                let (stdout, _) = finished.into_output();
                let over = stdout.over_limit();
                let bytes = Zeroizing::new(stdout.into_bytes());
                if over {
                    return Printed::Failed;
                }
                Printed::Output(bytes)
            }
            Some(_) => Printed::Failed,
            None => Printed::TimedOut,
        },
        Err(RunError::Start(_)) => Printed::Unstartable,
        // crumbkit-process could not wait for the program or read it, and
        // has killed and reaped its group; that is no timeout.
        Err(_) => Printed::Failed,
    }
}

/// Runs `words` with `input` on its standard input, mxv's own environment
/// with `set` added and `unset` left out, and mxv's own standard output and
/// error, so what it writes lands in the log of the app that runs mxv. It
/// waits at most `deadline`. It runs the `initdb`, the single-user
/// `postgres` and the `psql` of a workspace's postgres services, whose
/// input can hold a password, which crumbkit-process clears once written.
pub(crate) fn run_logged(
    words: &[String],
    set: &[(&str, &str)],
    unset: &[&str],
    input: Vec<u8>,
    deadline: Duration,
) -> Ran {
    run_piped(
        words,
        set,
        unset,
        input,
        deadline,
        (false, Capture::inherit()),
    )
}

/// Runs `words` as [`run_logged`] does, and keeps the first 64 KiB of its
/// standard output, which a query's rows go to, while its standard error
/// lands in the log, or is dropped when `quiet` is set, as `mxv up` drops
/// it. It runs the `mysql` client of a workspace's mysql services.
pub(crate) fn run_queried(
    words: &[String],
    set: &[(&str, &str)],
    unset: &[&str],
    input: Vec<u8>,
    deadline: Duration,
    quiet: bool,
) -> Ran {
    let stderr = if quiet {
        Capture::discard()
    } else {
        Capture::inherit()
    };
    run_piped(words, set, unset, input, deadline, (true, stderr))
}

/// Runs `words` for [`run_logged`] and [`run_queried`], keeping its
/// standard output when the first of `output` is set, with the standard
/// error the second names.
fn run_piped(
    words: &[String],
    set: &[(&str, &str)],
    unset: &[&str],
    input: Vec<u8>,
    deadline: Duration,
    output: (bool, Capture),
) -> Ran {
    let (keep_stdout, stderr) = output;
    let Some((program, arguments)) = words.split_first() else {
        return Ran::Unstartable;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(arguments).envs(set.iter().copied());
    for name in unset {
        command.env_remove(name);
    }
    let stdout = if keep_stdout {
        Capture::from(Capture::whole(MOST_KEPT_BYTES).over(OverLimit::Sink))
    } else {
        Capture::inherit()
    };
    let options = RunOptions::new()
        .stdin(Input::Bytes(Zeroizing::new(input)))
        .stdout(stdout)
        .stderr(stderr)
        .scope(Scope::Child)
        .deadline(deadline_in(deadline));
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    match ran {
        Ok(finished) => match ran_to_its_end(&finished) {
            Some(status) => Ran::Exited {
                success: status.success(),
                stdout: if keep_stdout {
                    finished.into_output().0.into_bytes()
                } else {
                    Vec::new()
                },
            },
            None => Ran::TimedOut,
        },
        Err(RunError::Start(_)) => Ran::Unstartable,
        Err(_) => Ran::TimedOut,
    }
}

/// Replaces mxv with `words`, a program and its arguments, in mxv's own
/// environment with `unset` left out, so the program keeps mxv's process
/// id and phase's keeper signals it directly. It returns only when the
/// program cannot be started, with the reason.
pub(crate) fn exec(words: &[String], unset: &[&str]) -> std::io::Error {
    let Some((program, arguments)) = words.split_first() else {
        return std::io::Error::other("the command is empty");
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(arguments);
    for name in unset {
        command.env_remove(name);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs starts the programs other than git, and `mxv phase postgres` becomes the server that phase supervises (PROC-1)"
    )]
    std::os::unix::process::CommandExt::exec(&mut command)
}

/// Returns the exit status of `finished` when its child ran to its own end,
/// or `None` when the run stopped it at its deadline or on a cancel.
pub(crate) fn ran_to_its_end(finished: &ChildFinished) -> Option<ExitStatus> {
    match finished.outcome() {
        Outcome::Ended(status) => Some(exit_status(status)),
        Outcome::TimedOut | Outcome::Stopped(_) => None,
        _ => None,
    }
}

/// Returns the exit status that `status`, as crumbkit-process reaped it,
/// stands for, so the library's readers of a status keep the standard
/// library's type.
pub(crate) fn exit_status(status: Status) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt as _;
    match status {
        Status::Signal(signal) => ExitStatus::from_raw(signal & 0x7f),
        Status::Code(code) => ExitStatus::from_raw((code & 0xff) << 8),
        // A status that a later crumbkit-process adds reads as a failure.
        _ => ExitStatus::from_raw(1 << 8),
    }
}

/// Returns the deadline `wait` from now, or a century from now when `wait`
/// is too long for an [`Instant`] to hold.
pub(crate) fn deadline_in(wait: Duration) -> Instant {
    let start = clock::now();
    start
        .checked_add(wait)
        .or_else(|| start.checked_add(Duration::from_secs(100 * 365 * 24 * 60 * 60)))
        .unwrap_or(start)
}

#[cfg(test)]
mod tests;
