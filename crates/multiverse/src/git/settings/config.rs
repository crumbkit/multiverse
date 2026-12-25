//! Reads the entries of git's config with their scopes, and asks git for the
//! other settings that choose the proxy of a fetch: a variable of its
//! environment, the URL of origin and the `http.proxy` that matches it.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::Unknown;
use crate::git::{LOCAL_DEADLINE, MOST_OUTPUT_BYTES, run_with, trimmed};

/// The config that holds an entry of `git config --list --show-scope`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// The person's own config: the `system`, `global` and `command`
    /// scopes.
    Person,
    /// The `local` scope, the repository's `.git/config`.
    Repository,
    /// The `worktree` scope, or a scope that git cannot name.
    Checkout,
}

/// One entry of `git config --list --show-scope`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::git) struct Entry {
    /// The config that holds the entry.
    pub(super) scope: Scope,
    /// The key as git prints it: the section and the name in lower case,
    /// and a subsection as it was written.
    pub(super) key: String,
    /// The value, empty when the key has none.
    pub(super) value: String,
}

impl Entry {
    /// Returns an entry of the config `scope`.
    #[cfg(test)]
    pub(super) fn new(scope: Scope, key: &str, value: &str) -> Self {
        Self {
            scope,
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    /// Reports whether the repository's own config holds the entry.
    pub(super) fn own(&self) -> bool {
        self.scope != Scope::Person
    }
}

/// Returns the entries of `listing`, which `git config --list --show-scope
/// --null` printed: for each entry, its scope, a NUL, its key, a line break
/// and its value, and a NUL. A key without a value has no line break. A
/// scope that git cannot name counts as the checkout's own.
pub(super) fn entries(listing: &str) -> Vec<Entry> {
    let mut parts = listing.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(setting)) = (parts.next(), parts.next()) {
        let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
        entries.push(Entry {
            scope: match scope {
                "system" | "global" | "command" => Scope::Person,
                "local" => Scope::Repository,
                _ => Scope::Checkout,
            },
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    entries
}

/// The entries that stand in for a repository's config that mxv could not
/// read: the repository's own config names a proxy, and the person's own
/// config is `person`, so the fetch uses the proxy that the person names
/// for origin.
pub(super) fn unread(person: Vec<Entry>) -> Vec<Entry> {
    let mut entries = vec![Entry {
        scope: Scope::Checkout,
        key: "http.proxy".to_owned(),
        value: String::new(),
    }];
    entries.extend(person.into_iter().filter(|entry| !entry.own()));
    entries
}

/// Returns `entries`, the config of a checkout that is a git worktree of
/// another repository, with the `local` scope counted as the person's: it
/// is the config of the person's own repository, which the worktree shares.
pub(super) fn of_a_worktree(entries: Vec<Entry>) -> Vec<Entry> {
    entries
        .into_iter()
        .map(|entry| Entry {
            scope: match entry.scope {
                Scope::Repository | Scope::Person => Scope::Person,
                Scope::Checkout => Scope::Checkout,
            },
            ..entry
        })
        .collect()
}

/// The arguments of the command that lists a repository's config with the
/// scope of each entry, which [`entries`] reads.
pub(super) const LIST_CONFIG: [&str; 4] = ["config", "--list", "--show-scope", "--null"];

/// A git directory that cannot exist, because `/dev/null` is not a
/// directory. A `git config` that names it reads no repository's config.
const NO_REPOSITORY: &str = "--git-dir=/dev/null/no-repository";

/// The arguments of the command that lists the person's own config, which
/// git reads with no repository, with the scope of each entry.
pub(super) const LIST_PERSONS_CONFIG: [&str; 5] =
    [NO_REPOSITORY, "config", "--list", "--show-scope", "--null"];

/// The key under which [`variable`] asks git for a variable's value.
const VARIABLE_KEY: &str = "mxv.variable";

/// Returns the value of the variable `name` in the environment of the git
/// commands that mxv starts in `dir`, or `None` when it is not set, or
/// [`Unknown`] when git fails for another reason or takes too long. git's
/// `--config-env` reads it, and exits with status 128 and says that the
/// variable is missing when it is not set.
pub(super) fn variable(dir: &Path, name: &str) -> Result<Option<String>, Unknown> {
    let option = format!("--config-env={VARIABLE_KEY}={name}");
    let read = run_with(
        dir,
        [
            NO_REPOSITORY,
            option.as_str(),
            "config",
            "--get",
            VARIABLE_KEY,
        ],
        &[],
        "config --get",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
    .map_err(|_| Unknown)?;
    if read.status.success() {
        Ok(Some(trimmed(&read.stdout)))
    } else if read.status.code() == Some(128)
        && read.stderr.contains("missing environment variable")
    {
        Ok(None)
    } else {
        Err(Unknown)
    }
}

/// Returns the entries of the config that `git -C <dir> <args>` lists, or
/// `None` when git fails, takes too long or prints more than mxv reads.
pub(super) fn listed<const N: usize>(dir: &Path, args: [&str; N]) -> Option<Vec<Entry>> {
    run_with(
        dir,
        args,
        &[],
        "config --list",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
    .ok()
    .filter(|listed| {
        listed.status.success()
            && u64::try_from(listed.stdout.len()).unwrap_or(u64::MAX) < MOST_OUTPUT_BYTES
    })
    .map(|listed| entries(&listed.stdout))
}

/// Reports whether the checkout `dir` is a git worktree of another
/// repository, whose git directory is not the directory that holds the
/// repository's config, or [`Unknown`] when git cannot tell.
pub(super) fn worktree(dir: &Path) -> Result<bool, Unknown> {
    let read = run_with(
        dir,
        [
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
        &[],
        "rev-parse",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
    .map_err(|_| Unknown)?;
    if !read.status.success() {
        return Err(Unknown);
    }
    let mut lines = read.stdout.lines();
    match (lines.next(), lines.next()) {
        (Some(git_dir), Some(common)) => Ok(git_dir != common),
        _ => Err(Unknown),
    }
}

/// Returns the URL that git fetches origin in `dir` from, which `git remote
/// get-url origin` prints after the `url.<base>.insteadOf` rewrites of
/// git's config, or `None` when git cannot read it.
pub(super) fn fetched_url(dir: &Path) -> Option<String> {
    run_with(
        dir,
        ["remote", "get-url", "origin"],
        &[],
        "remote get-url",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
    .ok()
    .filter(|read| read.status.success())
    .map(|read| trimmed(&read.stdout))
    .filter(|url| !url.is_empty())
}

/// Returns the value of `http.proxy` that git's `--get-urlmatch` picks for
/// `origin` from `proxies` alone, or `None` when none matches, which git
/// says with exit status 1, or [`Unknown`] when git fails for another
/// reason or takes too long. git reads no
/// repository's config, no system or global config and no other setting
/// of the environment, and `proxies` reaches it in the variables
/// `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>`.
/// `origin` is an http or https URL, so git does not read it as an option,
/// and git gets it without its password, which the match does not read.
pub(super) fn url_match(
    dir: &Path,
    proxies: &[&Entry],
    origin: &str,
) -> Result<Option<String>, Unknown> {
    let origin = without_password(origin);
    let mut env: Vec<(String, OsString)> = vec![
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".into()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".into()),
        ("GIT_CONFIG_PARAMETERS".to_owned(), OsString::new()),
        (
            "GIT_CONFIG_COUNT".to_owned(),
            proxies.len().to_string().into(),
        ),
    ];
    for (index, entry) in proxies.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), entry.key.clone().into()));
        env.push((
            format!("GIT_CONFIG_VALUE_{index}"),
            entry.value.clone().into(),
        ));
    }
    let env: Vec<(&str, &OsStr)> = env
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_os_str()))
        .collect();
    let matched = run_with(
        dir,
        [
            NO_REPOSITORY,
            "config",
            "--get-urlmatch",
            "http.proxy",
            origin.as_str(),
        ],
        &env,
        "config --get-urlmatch",
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )
    .map_err(|_| Unknown)?;
    match matched.status.code() {
        Some(0) => Ok(Some(trimmed(&matched.stdout))),
        Some(1) => Ok(None),
        _ => Err(Unknown),
    }
}

/// Returns `url`, such as `https://someone:secret@example.com/app.git`,
/// without the password of its user information, such as
/// `https://someone@example.com/app.git`. The user information ends at the
/// last `@` before the first `/`, `?` or `#` after `://`, and the password
/// is what follows its first `:`. A URL with no password is returned as it
/// is.
pub(super) fn without_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let Some((info, host)) = authority.rsplit_once('@') else {
        return url.to_owned();
    };
    let Some((user, _password)) = info.split_once(':') else {
        return url.to_owned();
    };
    format!("{scheme}://{user}@{host}{path}")
}
