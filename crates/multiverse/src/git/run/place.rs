//! Where a git command runs, and which repository it reads there.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variables that keep git from fetching an object that a partial clone
/// lacks. A git that does not know the first one may use no transport.
const NO_FETCH: [(&str, &str); 2] = [("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "")];

/// The folder in which a git command runs, and its repository.
#[derive(Clone, Copy, Debug)]
pub(in crate::git) struct Place<'a> {
    /// The folder.
    dir: &'a Path,
    /// The git directory that the command names, or `None` when git looks for
    /// it from the folder.
    git_dir: Option<&'a Path>,
}

impl<'a> Place<'a> {
    /// Returns the folder `dir` of a submodule, whose git directory `git_dir`
    /// the checkout around it keeps. Each command names both, so the `.git`
    /// entry in the folder says nothing about the repository, and git fetches no
    /// object that the submodule lacks.
    pub(in crate::git) const fn submodule(dir: &'a Path, git_dir: &'a Path) -> Self {
        Self {
            dir,
            git_dir: Some(git_dir),
        }
    }

    /// Returns the folder.
    pub(in crate::git) const fn dir(self) -> &'a Path {
        self.dir
    }

    /// Returns the git directory that the command names.
    pub(in crate::git) const fn git_dir(self) -> Option<&'a Path> {
        self.git_dir
    }

    /// Makes `command`, which runs in the folder, name the repository.
    pub(super) fn name(self, command: &mut Command) {
        if let Some(git_dir) = self.git_dir {
            command.args([
                option("--git-dir=", git_dir),
                OsString::from("--work-tree=."),
            ]);
            command.envs(NO_FETCH);
        }
    }
}

/// Returns `name`, the start of an option, with `path` as its value.
fn option(name: &str, path: &Path) -> OsString {
    let mut option = OsString::from(name);
    option.push(OsStr::new(path));
    option
}

impl<'a> From<&'a Path> for Place<'a> {
    fn from(dir: &'a Path) -> Self {
        Self { dir, git_dir: None }
    }
}

impl<'a> From<&'a PathBuf> for Place<'a> {
    fn from(dir: &'a PathBuf) -> Self {
        Self::from(dir.as_path())
    }
}
