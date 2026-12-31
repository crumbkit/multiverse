//! Reads the names and options of a clone that a clone rebuilt from its
//! mirror would lose.

use std::io;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use super::git_dir;
use super::rewritten::attribute_rules;
use crate::address::holds_sign_in;
use crate::backend::{Backend as _, LinkedWorktree, LocalNames};
use crate::error::Error;
use crate::git::{Git, LOCAL_DEADLINE, lines, run, run_ok, trimmed};
use crate::store;

/// Returns each linked worktree that the repository of the clone at `checkout`
/// lists, leaving out the clone itself and a worktree that git would prune,
/// because its directory is gone. Git keeps each one below `.git/worktrees`, so
/// a clone without that directory starts no process.
pub(in crate::git) fn linked_worktrees(checkout: &Path) -> Result<Vec<LinkedWorktree>, Error> {
    if !checkout.join(".git/worktrees").is_dir() {
        return Ok(Vec::new());
    }
    let listed = run_ok(
        checkout,
        ["worktree", "list", "--porcelain"],
        "worktree list",
        LOCAL_DEADLINE,
    )?;
    Ok(listed
        .split("\n\n")
        .skip(1)
        .filter(|block| !block.lines().any(|line| line.starts_with("prunable")))
        .filter_map(|block| {
            let value = |name: &str| block.lines().find_map(|line| line.strip_prefix(name));
            Some(LinkedWorktree {
                path: value("worktree ")?.to_owned(),
                head: value("HEAD ").map(str::to_owned),
            })
        })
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

/// The refspec that `git clone` gives `origin`.
const ORIGIN_FETCH: &str = "+refs/heads/*:refs/remotes/origin/*";

/// Reports whether a new clone writes the local configuration key `key`, which
/// names no remote and no branch, with `value`. `keeps_modes` says whether the
/// file system keeps the execute bit, which git finds out for itself. The other
/// keys that git finds out, or that say how the repository is stored, count
/// whatever they hold.
fn rebuilt_key(key: &str, value: &str, keeps_modes: bool) -> bool {
    match key {
        MAINTENANCE_AUTO => value == "false",
        "core.logallrefupdates" => value == "true",
        "core.filemode" => value == if keeps_modes { "true" } else { "false" },
        _ => matches!(
            key,
            "core.repositoryformatversion"
                | "core.bare"
                | "core.ignorecase"
                | "core.precomposeunicode"
                | "core.symlinks"
        ),
    }
}

/// Reports whether `key` is a mark that a tool writes for itself and writes
/// again, and that holds nothing of the person: the GitHub CLI's choice of a
/// remote and of a merge base, and those of an editor.
fn tool_mark(key: &str) -> bool {
    let var = key.rsplit_once('.').map_or(key, |(_, var)| var);
    (key.starts_with("remote.") && var == "gh-resolved")
        || (key.starts_with("branch.")
            && matches!(
                var,
                "gh-merge-base" | "vscode-merge-base" | "github-pr-owner-number"
            ))
}

/// What the local configuration of a clone is compared with to find the keys
/// that a rebuilt clone lacks.
struct Rebuilt {
    /// The branch that is checked out, whose upstream a restore sets again.
    current: Option<String>,
    /// Whether the person's own configuration, or the system's, makes git set
    /// `rebase` for each branch that tracks another.
    rebases: bool,
    /// Whether the file system keeps the execute bit.
    keeps_modes: bool,
}

impl Rebuilt {
    /// Reads what the clone at `checkout`, whose git directory is `dir`, is
    /// compared with.
    fn of(checkout: &Path, dir: &Path) -> Result<Self, Error> {
        use std::os::unix::fs::PermissionsExt as _;
        let printed = |args: &[&str], operation| -> Result<Option<String>, Error> {
            let found = run(checkout, args, operation, LOCAL_DEADLINE)?;
            Ok(found.status.success().then(|| trimmed(&found.stdout)))
        };
        let setup = |scope| {
            let key = "branch.autoSetupRebase";
            printed(&["config", scope, "--includes", "--get", key], "config")
        };
        let rebases = match setup("--global")? {
            Some(value) => Some(value),
            None => setup("--system")?,
        };
        // git makes this file without the execute bit, so one that has it lies
        // on a file system that gives the bit to every file.
        let head = std::fs::metadata(dir.join("HEAD"));
        Ok(Self {
            current: printed(
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                "symbolic-ref",
            )?,
            rebases: rebases.is_some_and(|value| {
                ["always", "remote"].contains(&value.to_ascii_lowercase().as_str())
            }),
            keeps_modes: head.is_ok_and(|head| head.permissions().mode() & 0o111 == 0),
        })
    }

    /// Reports whether a rebuilt clone holds `key` with `value`, where
    /// `entries` is the whole local configuration, or whether git sets it again
    /// by itself: a branch that tracks the branch of its own name on `origin`
    /// does so after the next switch or push.
    fn writes(&self, key: &str, value: &str, entries: &[(String, String)]) -> bool {
        // A clone writes one value of each key, so a second one would go.
        let only = |key: &str| {
            let mut found = entries.iter().filter(|(other, _)| other == key);
            let first = found.next().map(|(_, value)| value.as_str());
            first.filter(|_| found.next().is_none())
        };
        if only(key).is_none() {
            return false;
        }
        match key.strip_prefix("remote.") {
            Some("origin.url") => return true,
            Some("origin.fetch") => return value == ORIGIN_FETCH,
            Some(_) => return false,
            None => {}
        }
        let Some((branch, var)) = key
            .strip_prefix("branch.")
            .and_then(|rest| rest.rsplit_once('.'))
        else {
            return rebuilt_key(key, value, self.keeps_modes);
        };
        let merge = only(&format!("branch.{branch}.merge"));
        let usual = only(&format!("branch.{branch}.remote")) == Some("origin")
            && merge == Some(format!("refs/heads/{branch}").as_str());
        let current = self.current.as_deref() == Some(branch);
        match var {
            "remote" | "merge" => usual || (current && merge.is_some()),
            "rebase" => self.rebases && value == "true",
            _ => false,
        }
    }

    /// Reports whether the branch that is checked out tracks a branch of an
    /// address that holds user information, which the archive does not record.
    fn hides_upstream(&self, entries: &[(String, String)]) -> bool {
        let key = (self.current.as_ref()).map(|branch| format!("branch.{branch}.remote"));
        entries
            .iter()
            .any(|(other, value)| Some(other) == key.as_ref() && holds_sign_in(value))
    }
}

/// Returns each key of the configuration that `scope`, such as `--local`, gives
/// the checkout at `checkout`, with its value, without the marks of tools.
fn scoped_config(checkout: &Path, scope: &str) -> Result<Vec<(String, String)>, Error> {
    let listed = run_ok(
        checkout,
        ["config", scope, "--list", "-z"],
        "config",
        LOCAL_DEADLINE,
    )?;
    Ok(listed
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.split_once('\n').unwrap_or((entry, "")))
        .filter(|(key, _)| !tool_mark(key))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect())
}

/// Returns the digest of the values of `config` and of the bytes of each of
/// `hooks` in the git directory `dir`. The values can be secrets, so nothing
/// else leaves this module.
fn digest(config: &[(String, String)], dir: &Path, hooks: &[String]) -> String {
    let mut hasher = Sha256::new();
    for (key, value) in config {
        for part in [key, value] {
            hasher.update(part.len().to_le_bytes());
            hasher.update(part.as_bytes());
        }
    }
    for hook in hooks {
        // A hook that is no readable file has only its name.
        let bytes = store::read(dir.join("hooks").join(hook)).unwrap_or_default();
        hasher.update(bytes.len().to_le_bytes());
        hasher.update(&bytes);
    }
    store::hex_digest(&hasher.finalize())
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

/// Returns the rules of the file of exclude or attribute rules at `path`,
/// without its comments.
pub(super) fn rules(path: &Path) -> Result<Vec<String>, Error> {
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

/// Reports whether a file lies at any depth below `dir`, which can be missing.
fn holds_file(dir: &Path) -> Result<bool, Error> {
    let entries = store::entries_if_present(dir).map_err(|source| Error::Inaccessible {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let path = entry.path();
        if !path.is_dir() || holds_file(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Returns the configuration that only the worktree at `checkout` has, which git
/// reads when `extensions.worktreeConfig` is on. Everything else that a clone
/// holds alone, a worktree shares with its repository.
pub(in crate::git) fn worktree_names(checkout: &Path) -> Result<LocalNames, Error> {
    let extension = [
        "config",
        "--type=bool",
        "--get",
        "extensions.worktreeConfig",
    ];
    let on = run(checkout, extension, "config", LOCAL_DEADLINE)?;
    let file = git_dir(checkout)?.join("config.worktree");
    // Without the extension, `--worktree` lists the shared configuration.
    if trimmed(&on.stdout) != "true" || !file.is_file() {
        return Ok(LocalNames::default());
    }
    let entries = scoped_config(checkout, "--worktree")?;
    let mut config: Vec<String> = entries.iter().map(|(key, _)| key.clone()).collect();
    config.sort_unstable();
    config.dedup();
    Ok(LocalNames {
        digest: digest(&entries, checkout, &[]),
        config,
        ..LocalNames::default()
    })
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
    let remotes: Vec<String> = lines(&remotes)
        .into_iter()
        .filter(|remote| remote != "origin")
        .collect();
    let dir = git_dir(checkout)?;
    let entries = scoped_config(checkout, "--local")?;
    let rebuilt = Rebuilt::of(checkout, &dir)?;
    let named = |key: &str| {
        let name = (key.strip_prefix("remote.")).and_then(|rest| rest.rsplit_once('.'));
        name.is_some_and(|(name, _)| remotes.iter().any(|remote| remote == name))
    };
    let mut config: Vec<String> = entries
        .iter()
        .filter(|(key, value)| !named(key) && !rebuilt.writes(key, value, &entries))
        .map(|(key, _)| key.clone())
        .collect();
    config.sort_unstable();
    config.dedup();
    let copied = if let Some(source) = source.filter(|source| source.is_dir()) {
        rules(&Git.exclude_file(source)?)?
    } else {
        Vec::new()
    };
    let excludes = rules(&Git.exclude_file(checkout)?)?
        .into_iter()
        .filter(|rule| !copied.contains(rule))
        .collect();
    let hooks = hooks(&dir)?;
    Ok(LocalNames {
        digest: digest(&entries, &dir, &hooks),
        hooks,
        config,
        excludes,
        attributes: attribute_rules(&dir)?,
        worktrees: linked_worktrees(checkout)?
            .into_iter()
            .map(|worktree| worktree.path)
            .collect(),
        lfs_objects: holds_file(&dir.join("lfs/objects"))?,
        hides_upstream: rebuilt.hides_upstream(&entries),
        remotes,
    })
}
