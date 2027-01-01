//! The git commands that make, read and remove a checkout, and that find the
//! repository whose files a directory holds.

use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::concealed::own_changes;
use super::{
    CHECKOUT_DEADLINE, Finished, Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, run, run_fed,
    run_ok, trimmed,
};
use crate::backend::{Changes, Head, Repository, SkipsSubmodules};
use crate::error::Error;
use crate::mirror::redacted;

impl SkipsSubmodules for Git {
    fn changes_outside_submodules(&self, checkout: &Path) -> Result<Changes, Error> {
        own_changes(checkout, "--ignore-submodules=all")
    }
}

pub(super) fn repository(path: &Path) -> Result<Repository, Error> {
    // A path that names nothing is shown as the person gave it, which may be a URL
    // with a password that names no origin.
    let not_found = || Error::RepositoryNotFound {
        path: PathBuf::from(redacted(&path.to_string_lossy())),
    };
    if !path.is_dir() {
        return Err(not_found());
    }
    // A repository is one with a `.git`, or a git worktree or a submodule of
    // one. Tracked files can have the layout of a git directory, and git takes
    // a directory of them for a repository unless this setting is `explicit`.
    // git before 2.38 does not know the setting, so the top level that it
    // prints must hold a `.git` too. Every later command runs in that top
    // level, where git reads the `.git` before anything else.
    let toplevel = run(
        path,
        [
            "-c",
            "safe.bareRepository=explicit",
            "rev-parse",
            "--show-toplevel",
        ],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    if !toplevel.status.success() {
        return Err(not_found());
    }
    let root = PathBuf::from(trimmed(&toplevel.stdout));
    if root.as_os_str().is_empty() || root.join(".git").symlink_metadata().is_err() {
        return Err(not_found());
    }
    let origin = run(
        &root,
        ["remote", "get-url", "origin"],
        "remote get-url",
        LOCAL_DEADLINE,
    )?;
    if !origin.status.success() {
        return Err(Error::NoOrigin { repository: root });
    }
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repository".to_owned());
    Ok(Repository { root, name })
}

pub(super) fn head<'a>(at: impl Into<Place<'a>>) -> Result<Head, Error> {
    let at = at.into();
    // A checkout that lost its `.git` inside another repository reads
    // that repository, so the caller compares the top level with the
    // checkout.
    let toplevel = run(
        at,
        ["rev-parse", "--show-toplevel"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    let commit = run(
        at,
        ["rev-parse", "--verify", "--quiet", "HEAD"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    // `symbolic-ref --quiet` exits with 1 and prints nothing for a
    // detached `HEAD`.
    let branch = run(
        at,
        ["symbolic-ref", "--quiet", "--short", "HEAD"],
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?;
    let named = |finished: &Finished| {
        finished
            .status
            .success()
            .then(|| trimmed(&finished.stdout))
            .filter(|text| !text.is_empty())
    };
    Ok(Head {
        toplevel: named(&toplevel).map(PathBuf::from),
        branch: named(&branch),
        commit: named(&commit),
    })
}

pub(super) fn tracks(checkout: &Path, path: &str) -> Result<bool, Error> {
    // `:(literal)` keeps git from reading the path's `*` or `?` as a
    // pattern, so the listing names the path itself.
    let pathspec = format!(":(literal){path}");
    let listed = run_ok(
        checkout,
        ["ls-files", "-z", "--cached", "--", pathspec.as_str()],
        "ls-files",
        LOCAL_DEADLINE,
    )?;
    Ok(!listed.is_empty())
}

pub(super) fn ignores(checkout: &Path, paths: &[PathBuf]) -> Result<bool, Error> {
    if paths.is_empty() {
        return Ok(true);
    }
    // The `./` keeps git from reading a name that starts with `:` as a
    // pattern. `-z` ends each path with NUL, so no name is quoted.
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(b"./");
        input.extend_from_slice(path.as_os_str().as_bytes());
        input.push(0);
    }
    let asked = run_fed(
        checkout,
        ["check-ignore", "-z", "--stdin"],
        &[],
        Some(input),
        "check-ignore",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?;
    match asked.status.code() {
        // git prints each path that a rule ignores, and exits with 1 when it
        // prints none.
        Some(0 | 1) => Ok(asked.stdout.matches('\0').count() == paths.len()),
        _ => Err(asked.failure("check-ignore", checkout)),
    }
}

pub(super) fn superproject(repository: &Path) -> Result<Option<PathBuf>, Error> {
    let shown = run_ok(
        repository,
        ["rev-parse", "--show-superproject-working-tree"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    let holder = trimmed(&shown);
    Ok((!holder.is_empty()).then(|| PathBuf::from(holder)))
}

pub(super) fn exclude_file<'a>(at: impl Into<Place<'a>>) -> Result<PathBuf, Error> {
    let at = at.into();
    let path = run_ok(
        at,
        ["rev-parse", "--git-path", "info/exclude"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    // git prints the path relative to the directory it ran in, unless
    // it is absolute.
    Ok(at.dir().join(trimmed(&path)))
}

pub(super) fn switch_branch(checkout: &Path, branch: &str) -> Result<String, Error> {
    run_ok(
        checkout,
        ["checkout", "--quiet", branch, "--"],
        "checkout",
        CHECKOUT_DEADLINE,
    )?;
    let commit = run_ok(checkout, ["rev-parse", "HEAD"], "rev-parse", LOCAL_DEADLINE)?;
    Ok(trimmed(&commit))
}
