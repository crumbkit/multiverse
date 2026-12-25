//! Reads the names and options of a clone that a clone rebuilt from its
//! mirror would lose.

use std::io;
use std::path::Path;

use super::git_dir;
use crate::backend::{Backend as _, LocalNames};
use crate::error::Error;
use crate::git::{Git, LOCAL_DEADLINE, lines, run_ok};
use crate::store;

/// Returns the directory of each linked worktree that the repository of
/// the clone at `checkout` lists, leaving out the clone itself.
fn linked_worktrees(checkout: &Path) -> Result<Vec<String>, Error> {
    let listed = run_ok(
        checkout,
        ["worktree", "list", "--porcelain"],
        "worktree list",
        LOCAL_DEADLINE,
    )?;
    Ok(listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .skip(1)
        .map(str::to_owned)
        .collect())
}

/// The configuration key that every clone made from a mirror sets to
/// false. Git ends a commit, fetch, merge or pull by starting `git
/// maintenance run --auto --detach`, which runs in the clone for a moment
/// after that command returns, and the in-use check of `mxv remove` and
/// `mxv archive` would count it. The clone reads most of its objects from
/// the mirror, and a person can still run `git maintenance run` there.
const MAINTENANCE_AUTO: &str = "maintenance.auto";

/// The options of the `git clone` that makes a clone from a mirror, after
/// `clone` and before the paths.
pub(in crate::git) const CLONE_OPTIONS: [&str; 5] = [
    "--quiet",
    "--shared",
    "--no-checkout",
    "--template=",
    "--config=maintenance.auto=false",
];

/// Reports whether a new clone writes the local configuration key `key`, or
/// another report names what it holds, as for a remote or a branch.
fn rebuilt_key(key: &str) -> bool {
    key == MAINTENANCE_AUTO
        || key.starts_with("remote.")
        || key.starts_with("branch.")
        || matches!(
            key,
            "core.repositoryformatversion"
                | "core.filemode"
                | "core.bare"
                | "core.logallrefupdates"
                | "core.ignorecase"
                | "core.precomposeunicode"
                | "core.symlinks"
        )
}

/// Returns each hook in the git directory `dir`. Git's own examples end
/// with `.sample` and do nothing.
fn hooks(dir: &Path) -> Result<Vec<String>, Error> {
    let hooks = dir.join("hooks");
    let entries = store::entries_if_present(&hooks).map_err(|source| Error::Inaccessible {
        path: hooks,
        source,
    })?;
    let mut names = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".sample") {
            names.push(name);
        }
    }
    names.sort_unstable();
    Ok(names)
}

/// Returns the rules of the exclude file at `path`, without its comments.
fn exclude_rules(path: &Path) -> Result<Vec<String>, Error> {
    let text = match store::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(Error::Inaccessible {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    Ok(lines(&text)
        .into_iter()
        .filter(|rule| !rule.starts_with('#'))
        .collect())
}

/// Returns what the clone at `checkout` holds that a clone rebuilt from its
/// mirror at `mirror` and the person's repository at `source` would not.
/// A clone made from an origin has no `source`, and a rebuilt clone copies
/// no exclude rules into it.
pub(in crate::git) fn local_names(
    checkout: &Path,
    source: Option<&Path>,
) -> Result<LocalNames, Error> {
    let remotes = run_ok(checkout, ["remote"], "remote", LOCAL_DEADLINE)?;
    let config = run_ok(
        checkout,
        ["config", "--local", "--name-only", "--list"],
        "config",
        LOCAL_DEADLINE,
    )?;
    let mut config: Vec<String> = lines(&config)
        .into_iter()
        .filter(|key| !rebuilt_key(key))
        .collect();
    config.sort_unstable();
    config.dedup();
    let copied = if let Some(source) = source.filter(|source| source.is_dir()) {
        exclude_rules(&Git.exclude_file(source)?)?
    } else {
        Vec::new()
    };
    let excludes = exclude_rules(&Git.exclude_file(checkout)?)?
        .into_iter()
        .filter(|rule| !copied.contains(rule))
        .collect();
    Ok(LocalNames {
        hooks: hooks(&git_dir(checkout)?)?,
        config,
        excludes,
        worktrees: linked_worktrees(checkout)?,
        remotes: lines(&remotes)
            .into_iter()
            .filter(|remote| remote != "origin")
            .collect(),
    })
}
