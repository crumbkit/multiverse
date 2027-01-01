//! Runs a git command whose answer decides which commits are deleted.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use super::{Finished, LOCAL_DEADLINE, MOST_OUTPUT_BYTES, Place, command_in, finish};
use crate::backend::RefHolder;
use crate::error::Error;

/// The variables that make git answer from the objects of one repository as
/// they are:
///
/// - No graft file, the repository's own `info/grafts` included, and no
///   replacement reference gives a commit other parents than its own.
/// - Git fetches no object that a partial clone lacks, and fails. A git that
///   does not know `GIT_NO_LAZY_FETCH` may use no transport, so it fails too.
const ALONE: [(&str, &str); 4] = [
    ("GIT_GRAFT_FILE", "/dev/null"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_ALLOW_PROTOCOL", ""),
];

/// A repository whose references and objects are read, and how git finds it.
/// Every command that decides which commits a removal or the expiry of an
/// archive deletes goes through it, with the variables of [`ALONE`].
#[derive(Clone, Copy)]
pub(in crate::git) struct Reads<'a> {
    /// The directory in which git runs.
    dir: &'a Path,
    /// The git directory that the command names, or `None` when git looks for
    /// it from `dir`.
    git_dir: Option<&'a Path>,
}

impl<'a> Reads<'a> {
    /// Reads the repository that git finds from `dir`: a checkout, or the git
    /// directory of a submodule of one.
    pub(in crate::git) const fn found_from(dir: &'a Path) -> Self {
        Self { dir, git_dir: None }
    }

    /// Reads the repository of `at`.
    pub(in crate::git) fn at(at: impl Into<Place<'a>>) -> Self {
        let at = at.into();
        Self {
            dir: at.dir(),
            git_dir: at.git_dir(),
        }
    }

    /// Reads the git directory `dir`, and never a repository inside it.
    pub(in crate::git) fn git_dir(dir: &'a Path) -> Self {
        Self {
            dir,
            git_dir: Some(Path::new(".")),
        }
    }

    /// Reads the repository that `entry` is, a `.git` entry or a bare
    /// repository. Git runs in the folder around it.
    pub(in crate::git) fn entry(entry: &'a Path) -> Self {
        Self {
            dir: entry.parent().unwrap_or(entry),
            git_dir: Some(entry),
        }
    }

    /// Returns the directory in which git runs.
    pub(in crate::git) const fn dir(self) -> &'a Path {
        self.dir
    }

    /// Returns the start of a git command that reads the repository.
    pub(in crate::git) fn command(self) -> Command {
        let mut command = command_in(self.dir.into());
        command.envs(ALONE);
        if let Some(git_dir) = self.git_dir {
            let mut named = OsString::from("--git-dir=");
            named.push(git_dir);
            // The config can name a work tree that is gone, and no command
            // here reads one.
            command.arg(named).arg("--work-tree=.");
        }
        command
    }

    /// Runs `args`, keeps the first `kept` bytes of what git prints, and
    /// returns that and how git exited.
    pub(in crate::git) fn run_keeping<S: AsRef<str>>(
        self,
        args: &[S],
        operation: &'static str,
        kept: u64,
    ) -> Result<Finished, Error> {
        self.run_fed(args, None, operation, kept)
    }

    /// Runs `args` with `input`, when given, on standard input, keeps the first
    /// `kept` bytes of what git prints, and returns that and how git exited.
    pub(in crate::git) fn run_fed<S: AsRef<str>>(
        self,
        args: &[S],
        input: Option<Vec<u8>>,
        operation: &'static str,
        kept: u64,
    ) -> Result<Finished, Error> {
        let mut command = self.command();
        command.args(args.iter().map(AsRef::as_ref));
        finish(command, self.dir, input, operation, LOCAL_DEADLINE, kept)
    }

    /// Runs `args` and returns what git printed and how it exited.
    pub(in crate::git) fn run<S: AsRef<str>>(
        self,
        args: &[S],
        operation: &'static str,
    ) -> Result<Finished, Error> {
        self.run_keeping(args, operation, MOST_OUTPUT_BYTES)
    }

    /// Runs `args` and returns what git printed, or its failure.
    pub(in crate::git) fn run_ok<S: AsRef<str>>(
        self,
        args: &[S],
        operation: &'static str,
    ) -> Result<String, Error> {
        self.run_fed_ok(args, None, operation)
    }

    /// Runs `args` with `input`, when given, on standard input, and returns what
    /// git printed, or its failure.
    pub(in crate::git) fn run_fed_ok<S: AsRef<str>>(
        self,
        args: &[S],
        input: Option<Vec<u8>>,
        operation: &'static str,
    ) -> Result<String, Error> {
        self.run_fed(args, input, operation, MOST_OUTPUT_BYTES)?
            .ok(operation, self.dir)
    }
}

/// Runs `args` in the repository of `holder` alone, as [`Reads`] does, with
/// `input` on its standard input. The caller deletes what git says `origin`
/// holds, so the answer must be about that repository as it is.
pub(in crate::git) fn run_unswayed<'a>(
    holder: RefHolder<'_>,
    args: impl IntoIterator<Item = &'a str>,
    input: Option<Vec<u8>>,
    operation: &'static str,
) -> Result<String, Error> {
    let dir = holder.path();
    let reads = match holder {
        RefHolder::Mirror(mirror) => Reads::git_dir(mirror),
        RefHolder::Repository(repository) => Reads::found_from(repository),
    };
    let mut command = reads.command();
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
