//! The git commands that make, read and remove a checkout, and that find the
//! repository whose files a directory holds.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::{
    CHECKOUT_DEADLINE, Finished, Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, run, run_fed,
    run_keeping, run_ok, trimmed,
};
use crate::backend::{Changes, Head, Listed, Repository, SkipsSubmodules};
use crate::error::Error;

impl SkipsSubmodules for Git {
    fn changes_outside_submodules(&self, checkout: &Path) -> Result<Changes, Error> {
        changes(checkout, "--ignore-submodules=all")
    }
}

pub(super) fn repository(path: &Path) -> Result<Repository, Error> {
    let not_found = || Error::RepositoryNotFound {
        path: path.to_path_buf(),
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

pub(super) fn add_checkout(
    repository: &Path,
    checkout: &Path,
    branch: &str,
) -> Result<String, Error> {
    run_ok(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--quiet"),
            checkout.as_os_str(),
            OsStr::new(branch),
        ],
        "worktree add",
        CHECKOUT_DEADLINE,
    )?;
    let commit = run_ok(checkout, ["rev-parse", "HEAD"], "rev-parse", LOCAL_DEADLINE)?;
    Ok(trimmed(&commit))
}

pub(super) fn listed_checkout(repository: &Path, checkout: &Path) -> Result<Option<Listed>, Error> {
    let listed = run_ok(
        repository,
        ["worktree", "list", "--porcelain"],
        "worktree list",
        LOCAL_DEADLINE,
    )?;
    Ok(find_listed(&listed, checkout))
}

pub(super) fn checkouts_on(repository: &Path, branch: &str) -> Result<Vec<PathBuf>, Error> {
    let listed = run_ok(
        repository,
        ["worktree", "list", "--porcelain"],
        "worktree list",
        LOCAL_DEADLINE,
    )?;
    let on = format!("branch refs/heads/{branch}");
    let holds = |block: &&str| {
        block.lines().any(|line| line == on)
            && !block.lines().any(|line| line.starts_with("prunable"))
    };
    Ok(listed
        .split("\n\n")
        .filter(holds)
        .filter_map(|block| block.lines().next()?.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect())
}

pub(super) fn unlock_checkout(repository: &Path, checkout: &Path) -> Result<(), Error> {
    run_ok(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("unlock"),
            checkout.as_os_str(),
        ],
        "worktree unlock",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

pub(super) fn head(checkout: &Path) -> Result<Head, Error> {
    // A checkout that lost its `.git` inside another repository reads
    // that repository, so the caller compares the top level with the
    // checkout.
    let toplevel = run(
        checkout,
        ["rev-parse", "--show-toplevel"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    let commit = run(
        checkout,
        ["rev-parse", "--verify", "--quiet", "HEAD"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    // `symbolic-ref --quiet` exits with 1 and prints nothing for a
    // detached `HEAD`.
    let branch = run(
        checkout,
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

/// Returns the changes of `checkout`, with `submodules`, the option of `git
/// status` that says whether a submodule's changes count.
pub(super) fn changes(checkout: &Path, submodules: &str) -> Result<Changes, Error> {
    // `--ignored=matching` names each path that an ignore rule
    // matches, and names a matched directory once, such as
    // `web/node_modules/`, so a large build directory costs one line
    // and keeps the name that marks it disposable.
    let status = run_keeping(
        checkout,
        [
            // A status refreshes the index when it can, which would
            // count as a change of the checkout. `--no-optional-locks`
            // keeps it from writing anything.
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--ignored=matching",
            // Count a submodule's changes whatever the configuration says.
            submodules,
            // `-z` ends each entry with NUL and never quotes a path,
            // so a path with a space or a non-ASCII character keeps
            // its name.
            "-z",
        ],
        "status",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("status", checkout)?;
    let mut changes = Changes::default();
    let mut entries = status.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        if let Some(path) = entry.strip_prefix("!! ") {
            changes.ignored.push(path.to_owned());
            continue;
        }
        // A rename or a copy names its source in the next entry.
        if entry.starts_with(['R', 'C']) {
            entries.next();
        }
        changes.changed.push(entry.to_owned());
    }
    Ok(changes)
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

pub(super) fn remove_checkout(
    repository: &Path,
    checkout: &Path,
    force: bool,
) -> Result<(), Error> {
    let mut args = vec![OsStr::new("worktree"), OsStr::new("remove")];
    if force {
        args.push(OsStr::new("--force"));
    }
    args.push(checkout.as_os_str());
    run_ok(repository, args, "worktree remove", LOCAL_DEADLINE).map(drop)
}

pub(super) fn prune_checkouts(repository: &Path) -> Result<(), Error> {
    run_ok(
        repository,
        ["worktree", "prune"],
        "worktree prune",
        LOCAL_DEADLINE,
    )
    .map(drop)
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

pub(super) fn exclude_file(repository: &Path) -> Result<PathBuf, Error> {
    let path = run_ok(
        repository,
        ["rev-parse", "--git-path", "info/exclude"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    // git prints the path relative to the directory it ran in, unless
    // it is absolute.
    Ok(repository.join(trimmed(&path)))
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

/// Returns the entry for `checkout` in `listed`, the output of
/// `git worktree list --porcelain`, which holds one block of lines for each
/// checkout, separated by empty lines.
fn find_listed(listed: &str, checkout: &Path) -> Option<Listed> {
    let wanted = same_path(checkout);
    listed.split("\n\n").find_map(|block| {
        let mut lines = block.lines();
        let path = lines.next()?.strip_prefix("worktree ")?;
        if same_path(Path::new(path)) != wanted {
            return None;
        }
        let mut entry = Listed::default();
        for line in lines {
            if let Some(head) = line.strip_prefix("HEAD ") {
                entry.head = Some(head.to_owned());
            } else if line == "detached" {
                entry.detached = true;
            } else if line == "locked" {
                entry.locked = Some(String::new());
            } else if let Some(reason) = line.strip_prefix("locked ") {
                entry.locked = Some(reason.to_owned());
            }
        }
        Some(entry)
    })
}

/// Returns `path` with the symbolic links of its parent directories
/// resolved, so a path that git prints and the path that a record holds
/// compare equal on macOS, where `/var` leads to `/private/var`. The last
/// component stays as it is, so a symbolic link in place of a checkout
/// never compares equal to the checkout it leads to.
fn same_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}
