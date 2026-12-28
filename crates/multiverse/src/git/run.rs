//! Runs one git command and reads its result, for each module of the git
//! backend. The backend is the one module that starts processes (PROC-1).
//!
//! Every operation runs one `git` command, as follows (PROC-2):
//!
//! - Program: `git`, found on the `PATH` that the caller's process
//!   inherited. Whoever controls that `PATH` supplies its bytes.
//! - Arguments: separate values that each operation fixes, with the
//!   caller's paths, branch names and remote branch names as single
//!   values. No shell runs. A branch name comes from a
//!   [`WorkspaceName`](crate::WorkspaceName), so it never starts with `-`.
//!   A command on a bare mirror names the mirror with `--git-dir`, because
//!   git refuses to discover a bare repository when its
//!   `safe.bareRepository` setting is `explicit`. The caller says which
//!   commands are on a mirror. mxv does not infer it from the directory's
//!   contents, because a checkout's tracked files could imitate a git
//!   directory.
//! - Environment: the caller's environment, plus `GIT_TERMINAL_PROMPT=0`,
//!   so a fetch that needs a password fails instead of waiting for an
//!   answer that nobody gives, `SSH_ASKPASS_REQUIRE=force` and
//!   `SSH_ASKPASS=false`, so the ssh that git starts fails where it would
//!   have asked a question, as [`ssh`] describes, and `LC_ALL=C`, so the
//!   messages that the errors quote are in English. The fetch of a
//!   workspace clone's origin also gets the options and variables of
//!   [`settings`](super::settings), which replace a proxy that the clone's
//!   own config names. The commands that write the commits of
//!   an archive's uncommitted work also get `GIT_INDEX_FILE`, a temporary
//!   index under the archive's directory, so the checkout's own index
//!   stays as it is, and `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE`, the
//!   time of the archive's record, so the same work gives the same
//!   commits. [`run_sealed`] passes on nothing of the caller's environment but
//!   `PATH` and `HOME`.
//! - Streams and deadline: standard input is empty, except for a command
//!   that reads a list of commits from it, which could be longer than a
//!   command line may be. The module keeps the
//!   first [`MOST_OUTPUT_BYTES`] bytes of standard output and of standard
//!   error and discards the rest. A fetch has [`FETCH_DEADLINE`],
//!   `worktree add` has [`CHECKOUT_DEADLINE`], and every other command has
//!   [`LOCAL_DEADLINE`].
//! - End: crumbkit-process runs the child in mxv's own process group, so a
//!   Ctrl-C at the terminal reaches git too, and waits for it. A child
//!   that misses its deadline is killed and reaped, and the operation
//!   returns [`Error::TimedOut`]. The module stops only the direct child
//!   and not processes that git started, such as `ssh` (PROC-3). Once git
//!   has exited, the module reads its pipes for at most one second
//!   (`crumbkit_process::DRAIN_GRACE`), so a process that git started and
//!   that keeps a pipe open does not hold mxv. A fetch that is stopped can
//!   leave git's own lock files, which git reports on the next fetch. A
//!   checkout that `worktree add` leaves half made is reported by git's
//!   own error.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::Duration;

use crumbkit_process::{Capture, Input, OverLimit, RunError, RunOptions, Scope, Zeroizing};

use super::modules::is_module_git_dir;
use super::{GIT, LOCAL_DEADLINE, MOST_OUTPUT_BYTES, explanation, ssh};
use crate::backend::RefHolder;
use crate::clock::deadline_in;
use crate::error::Error;
use crate::process::ran_to_its_end;

/// The options of [`run_sealed`]. git reads them after every config file, so the
/// repository's config changes none of them:
///
/// - The checkout's own `.git` is the git directory and the checkout is the work
///   tree. Without a `.git` git fails, and never answers for a repository around
///   the checkout.
/// - No global excludes file counts. `core.hooksPath` and `core.fsmonitor` name
///   the programs that git could run, and there are none.
/// - Letter case counts, whatever the config says.
const SEALED: &[&str] = &[
    "--git-dir=.git",
    "--work-tree=.",
    "--no-pager",
    "-c",
    "core.excludesFile=/dev/null",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.ignoreCase=false",
];

/// What a finished git command printed and how it exited.
pub(super) struct Finished {
    /// The command's exit status.
    pub(super) status: ExitStatus,
    /// The kept bytes of standard output, as text.
    pub(super) stdout: String,
    /// The kept bytes of standard error, as text.
    pub(super) stderr: String,
}

impl Finished {
    /// Returns the failure of a command that exited with a failure.
    pub(super) fn failure(&self, operation: &'static str, dir: &Path) -> Error {
        Error::CommandFailed {
            operation,
            dir: dir.to_path_buf(),
            code: self.status.code(),
            message: explanation(self.status, &self.stderr),
        }
    }

    /// Returns standard output when the command succeeded, or its failure.
    pub(super) fn ok(self, operation: &'static str, dir: &Path) -> Result<String, Error> {
        if self.status.success() {
            Ok(self.stdout)
        } else {
            Err(self.failure(operation, dir))
        }
    }
}

/// Returns the lines of `text` that are not empty.
pub(super) fn lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Runs `git -C <dir> <args>` as the module docs describe, and returns
/// what it printed and how it exited.
pub(super) fn run<I, S>(
    dir: &Path,
    args: I,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_keeping(dir, args, operation, deadline, MOST_OUTPUT_BYTES)
}

/// Runs `git -C <dir> <args>` as [`run`] does, and returns what it printed
/// on standard output when it succeeded, or the failure of `operation` in
/// `dir` when it exited with a failure.
pub(super) fn run_ok<I, S>(
    dir: &Path,
    args: I,
    operation: &'static str,
    deadline: Duration,
) -> Result<String, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(dir, args, operation, deadline)?.ok(operation, dir)
}

/// Runs `git -C <mirror> --git-dir=. <args>` as [`run`] does. A bare mirror
/// has no working tree to discover it from, and git refuses that discovery
/// when its `safe.bareRepository` setting is `explicit`, so the command names
/// the mirror as its git directory.
pub(super) fn run_in_mirror<I, S>(
    mirror: &Path,
    args: I,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = args.into_iter().map(|arg| arg.as_ref().to_os_string());
    run(
        mirror,
        std::iter::once(OsString::from("--git-dir=.")).chain(args),
        operation,
        deadline,
    )
}

/// Runs `args` in `holder`, with [`run_in_mirror`] when the holder is a
/// mirror and with [`run`] otherwise.
pub(super) fn run_in_holder<I, S>(
    holder: RefHolder<'_>,
    args: I,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    match holder {
        RefHolder::Mirror(mirror) => run_in_mirror(mirror, args, operation, deadline),
        RefHolder::Repository(repository) => run(repository, args, operation, deadline),
    }
}

/// Runs `git -C <dir> <args>` as [`run`] does, and keeps the first `kept`
/// bytes of its standard output.
pub(super) fn run_keeping<I, S>(
    dir: &Path,
    args: I,
    operation: &'static str,
    deadline: Duration,
    kept: u64,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_with(dir, args, &[], operation, deadline, kept)
}

/// Runs `git -C <dir> <args>` as [`run_keeping`] does, with each variable
/// of `env` added to its environment.
pub(super) fn run_with<I, S>(
    dir: &Path,
    args: I,
    env: &[(&str, &OsStr)],
    operation: &'static str,
    deadline: Duration,
    kept: u64,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_fed(dir, args, env, None, operation, deadline, kept)
}

/// Runs `git -C <dir> <args>` as [`run`] does, with `input` on its
/// standard input.
pub(super) fn run_with_input<I, S>(
    dir: &Path,
    args: I,
    input: Vec<u8>,
    operation: &'static str,
    deadline: Duration,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_fed(
        dir,
        args,
        &[],
        Some(input),
        operation,
        deadline,
        MOST_OUTPUT_BYTES,
    )
}

/// Runs `git -C <dir> <args>` as [`run_with`] does, with `input`, when
/// given, written to its standard input.
pub(super) fn run_fed<I, S>(
    dir: &Path,
    args: I,
    env: &[(&str, &OsStr)],
    input: Option<Vec<u8>>,
    operation: &'static str,
    deadline: Duration,
    kept_bytes: u64,
) -> Result<Finished, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = command_in(dir);
    command.args(args).envs(env.iter().copied());
    finish(command, dir, input, operation, deadline, kept_bytes)
}

/// Runs `args` in `holder` as [`run_in_holder`] does, with `input` on its
/// standard input, in the repository of `holder` alone: the caller's `GIT_DIR`
/// and `GIT_COMMON_DIR` name no other one, and no graft file gives a commit
/// other parents than its own. The caller deletes what git says `origin`
/// holds, so the answer must be about that repository as it is.
pub(super) fn run_unswayed<'a>(
    holder: RefHolder<'_>,
    args: impl IntoIterator<Item = &'a str>,
    input: Option<Vec<u8>>,
    operation: &'static str,
) -> Result<String, Error> {
    let dir = holder.path();
    let mut command = command_in(dir);
    command
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_GRAFT_FILE", "/dev/null");
    if let RefHolder::Mirror(_) = holder {
        command.arg("--git-dir=.");
    }
    command.args(args);
    finish(
        command,
        dir,
        input,
        operation,
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )?
    .ok(operation, dir)
}

/// Runs `args` in the checkout at `dir` with `input` on its standard input and
/// an environment and options that no one but the caller of this function
/// chooses, as [`ssh::sealed_command`] and [`SEALED`] say. A grant depends on the
/// answer, so neither the environment of mxv nor the config of the repository
/// may change it or make git run a program. `env` holds the `PATH` that finds
/// git, and `HOME`.
pub(super) fn run_sealed(
    dir: &Path,
    env: &BTreeMap<String, String>,
    args: &[&str],
    input: Vec<u8>,
    operation: &'static str,
) -> Result<Finished, Error> {
    let mut command = ssh::sealed_command(dir, env);
    command.args(SEALED).args(args);
    finish(
        command,
        dir,
        Some(input),
        operation,
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
}

/// Returns the command `git -C <dir>`, for a submodule's git directory with a
/// work tree that exists.
fn command_in(dir: &Path) -> Command {
    let mut command = ssh::git_command(dir);
    if is_module_git_dir(dir) {
        // A submodule's git directory names its work tree in
        // `core.worktree`. After `git rm` deletes the submodule, that
        // directory is gone and git refuses to start, so the git
        // directory stands in as the work tree. The commands that read a
        // submodule's git directory read only its references and objects.
        command.arg("--work-tree=.");
    }
    command
}

/// Runs `command`, a git command in `dir`, with `input`, when given, on its
/// standard input, to its end.
fn finish(
    command: Command,
    dir: &Path,
    input: Option<Vec<u8>>,
    operation: &'static str,
    deadline: Duration,
    kept_bytes: u64,
) -> Result<Finished, Error> {
    // Each stream keeps its first bytes and reads the rest into nothing, so
    // git never blocks on a full pipe. The input is written on a thread of
    // crumbkit-process, so a child that fills its output pipe before it
    // reads all of its input cannot block this one. A child that exits
    // early makes the write stop, and its exit status reports why.
    let kept = |most: u64| {
        Capture::whole(usize::try_from(most).unwrap_or(usize::MAX)).over(OverLimit::Sink)
    };
    let options = RunOptions::new()
        .stdin(input.map_or(Input::Null, |input| Input::Bytes(Zeroizing::new(input))))
        .stdout(kept(kept_bytes))
        .stderr(kept(MOST_OUTPUT_BYTES))
        .scope(Scope::Child)
        .deadline(deadline_in(deadline));
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/git/run.rs is the module that starts processes (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    let timed_out = || Error::TimedOut {
        operation,
        dir: dir.to_path_buf(),
        deadline,
    };
    let finished = match ran {
        Ok(finished) => finished,
        Err(RunError::Start(source)) => {
            return Err(Error::ProgramMissing {
                program: GIT,
                source,
            });
        }
        // crumbkit-process could not wait for git or read its output, and
        // has killed and reaped it, as a failed wait did before.
        Err(_) => return Err(timed_out()),
    };
    let Some(status) = ran_to_its_end(&finished) else {
        return Err(timed_out());
    };
    let (stdout, stderr) = finished.into_output();
    Ok(Finished {
        status,
        stdout: String::from_utf8_lossy(stdout.bytes()).into_owned(),
        stderr: String::from_utf8_lossy(stderr.bytes()).into_owned(),
    })
}

/// Returns `line` without its trailing line break.
pub(super) fn trimmed(line: &str) -> String {
    line.trim_end_matches(['\n', '\r']).to_owned()
}
