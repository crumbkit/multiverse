//! The proxy of the fetch of a workspace clone's origin, which follows the
//! person's own git config rather than the clone's.
//!
//! git reads the `.git/config` of the repository it runs in. A proxy is a
//! host that a fetch over http or https contacts in place of the origin, so
//! a `remote.origin.proxy`, `http.proxy` or `http.<url>.proxy` in a clone's
//! own config would send the merged check's fetch to a host that mxv's
//! message does not name. Before that fetch, mxv reads the clone's config
//! with `git config --list --show-scope`. When the clone's own config (its
//! `local` and `worktree` scopes) sets one of these keys, mxv gives git
//! `remote.origin.proxy`, which git reads before `http.proxy`, with the
//! person's proxy for origin. mxv passes the value with
//! `--config-env=remote.origin.proxy=MXV_GIT_PROXY`, which git reads after
//! every config file, so the value, which may hold a password, is not on
//! git's command line. When the clone's own config names no proxy, the
//! fetch gets no option. A checkout that an older mxv made as a git
//! worktree shares the `local` config of the person's own repository, so
//! there only the `worktree` scope is the clone's own, and the `local`
//! scope is the person's. When mxv cannot read the clone's config, it
//! cannot tell whether the clone names a proxy, so the fetch uses the
//! person's proxy if git can tell that the checkout is not a worktree. When
//! git cannot tell whether the checkout is a worktree, or the checkout is a
//! worktree whose config mxv cannot read, the fetch does not run. When mxv
//! can read neither the clone's config nor the person's own config, the
//! fetch does not run either.
//!
//! The person's proxy for origin is the person's last `remote.origin.proxy`
//! in their own config, or else the `http.proxy` that git matches to
//! origin's URL among the person's `http.proxy` and `http.<url>.proxy`
//! keys, or else the proxy of the environment variable that git reads for
//! origin's scheme. Origin's URL is the one that `git remote get-url
//! origin` prints, after the `url.<base>.insteadOf` rewrites of git's
//! config, because git fetches from that URL and chooses its proxy by it.
//! git chooses the `http.proxy`, by the rules of `git config
//! --get-urlmatch`, which also match a `*` in a host and a user name. mxv
//! gives git origin's URL without its password, so the password is not on
//! git's command line. When mxv does not know origin's URL, the person's
//! last plain `http.proxy` applies to every URL, and the environment's
//! proxy is the one that both schemes share; when the person has an
//! `http.<url>.proxy` key or the schemes' proxies differ, mxv cannot tell
//! which proxy git would use, and the fetch does not run. The fetch also
//! does not run when git fails or takes too long to read one of the
//! variables or to match origin's URL, which mxv keeps apart from a
//! variable that is not set and a URL that no key matches. A value that is
//! empty turns proxying off, and mxv gives git an empty value only when the
//! person's config or environment sets one, when nothing names a proxy, or
//! when origin's URL is not an http or https URL, which git fetches
//! without these proxies.
//!
//! git gives curl the person's `no_proxy`, or else `NO_PROXY`, with the
//! proxy, and curl contacts a host that it lists directly. [`excluded`]
//! reads the list as curl does, so the proxy that mxv's message names is
//! one that git contacted.
//!
//! The rest of the clone's config, such as its hooks and the programs that
//! it names for git to run, applies to mxv's git commands in the clone as
//! it applies to every git command there.

use std::ffi::{OsStr, OsString};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;

use super::{Finished, LOCAL_DEADLINE, MOST_OUTPUT_BYTES, contact, run_with, trimmed};
use crate::error::Error;
use crate::repo_url::RepoUrl;

#[cfg(test)]
mod tests;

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
pub(super) struct Entry {
    /// The config that holds the entry.
    scope: Scope,
    /// The key as git prints it: the section and the name in lower case,
    /// and a subsection as it was written.
    key: String,
    /// The value, empty when the key has none.
    value: String,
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
    fn own(&self) -> bool {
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

/// mxv cannot tell which proxy the person's own settings give the fetch of
/// origin, so the fetch does not run.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unknown;

impl Unknown {
    /// Returns the error of a fetch of origin in `dir` that did not run.
    pub(super) fn error(self, operation: &'static str, dir: &Path) -> Error {
        Error::CommandFailed {
            operation,
            dir: dir.to_path_buf(),
            code: None,
            message: "mxv could not read git's settings, so it did not start the fetch".to_owned(),
        }
    }
}

/// The variable that holds the proxy that mxv gives git.
const VARIABLE: &str = "MXV_GIT_PROXY";

/// The options and the variables that make the fetch of origin use the
/// person's proxy rather than one that the repository's own config names.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Proxy {
    /// The options `--config-env=<key>=<variable>`, which go before git's
    /// subcommand.
    pub(super) args: Vec<OsString>,
    /// The variables that hold the values of the options.
    pub(super) env: Vec<(String, OsString)>,
}

impl Proxy {
    /// Runs `git -C <dir> <args>` with the options and variables of the
    /// proxy, as `run` does in the parent module.
    pub(super) fn run<I, S>(
        &self,
        dir: &Path,
        args: I,
        operation: &'static str,
        deadline: Duration,
    ) -> Result<Finished, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let env: Vec<(&str, &OsStr)> = self
            .env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_os_str()))
            .collect();
        let args = self
            .args
            .iter()
            .cloned()
            .chain(args.into_iter().map(|arg| arg.as_ref().to_os_string()));
        run_with(dir, args, &env, operation, deadline, MOST_OUTPUT_BYTES)
    }

    /// Returns the proxy that a fetch of `url` in `repository` with these
    /// options used, or `None` when git's settings name none or `url` is not
    /// an http or https URL, which git fetches without a proxy of these
    /// settings. It reads the settings as the fetch read them, so a proxy of
    /// the repository's own config, which the fetch ignored, is not the one
    /// it returns.
    pub(super) fn named_for(&self, repository: &Path, url: &RepoUrl) -> Option<contact::Proxy> {
        let RepoUrl::Remote {
            scheme: Some(scheme),
            host,
            ..
        } = url
        else {
            return None;
        };
        if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
            return None;
        }
        // A list that mxv cannot read may name the host, so the message
        // then names no proxy.
        let no_proxy = match variable(repository, "no_proxy").ok()? {
            Some(list) => Some(list),
            None => variable(repository, "NO_PROXY").ok()?,
        };
        if no_proxy.is_some_and(|list| excluded(host, &list)) {
            return None;
        }
        let address = url.to_string();
        let read = |args: &[&str]| {
            self.run(repository, args, "config", LOCAL_DEADLINE)
                .ok()
                .filter(|read| read.status.success())
                .map(|read| trimmed(&read.stdout))
        };
        let proxy = read(&["config", "--get", "remote.origin.proxy"])
            .or_else(|| read(&["config", "--get-urlmatch", "http.proxy", address.as_str()]))?;
        (!proxy.is_empty()).then(|| contact::Proxy::named(&proxy))
    }
}

/// Returns the options for the fetch of origin in a repository whose config
/// is `entries`, or [`Unknown`] when mxv cannot tell which proxy the
/// person's settings give it. `origin` returns the URL that git fetches
/// origin from, after the `url.<base>.insteadOf` rewrites of git's config,
/// or `None` when mxv cannot read it. `matched` returns the value that
/// git's `--get-urlmatch` picks for `http.proxy` and the URL it is given,
/// from the person's entries that it is given, or `None` when none
/// matches. `environment` returns the value of an environment variable of
/// git's, or `None` when it is not set. A read that `matched` or
/// `environment` could not finish is [`Unknown`].
pub(super) fn overrides(
    entries: &[Entry],
    origin: impl FnOnce() -> Option<String>,
    matched: impl FnOnce(&[&Entry], &str) -> Result<Option<String>, Unknown>,
    environment: impl Fn(&str) -> Result<Option<String>, Unknown>,
) -> Result<Proxy, Unknown> {
    if !entries
        .iter()
        .any(|entry| entry.own() && is_proxy(&entry.key))
    {
        return Ok(Proxy::default());
    }
    let theirs: Vec<&Entry> = entries.iter().filter(|entry| !entry.own()).collect();
    let value = match theirs
        .iter()
        .rfind(|entry| entry.key == "remote.origin.proxy")
    {
        Some(entry) => entry.value.clone(),
        None => {
            let proxies: Vec<&Entry> = theirs
                .iter()
                .copied()
                .filter(|entry| is_http_proxy(&entry.key))
                .collect();
            match origin() {
                // git fetches an origin of another scheme without these
                // proxies.
                Some(origin) => match http_scheme(&origin) {
                    Some(scheme) => {
                        let named = if proxies.is_empty() {
                            None
                        } else {
                            matched(&proxies, &origin)?
                        };
                        match named {
                            Some(named) => named,
                            None => from_environment(scheme, &environment)?.unwrap_or_default(),
                        }
                    }
                    None => String::new(),
                },
                None => unknown_origin(&proxies, &environment)?,
            }
        }
    };
    Ok(Proxy {
        args: vec![format!("--config-env=remote.origin.proxy={VARIABLE}").into()],
        env: vec![(VARIABLE.to_owned(), value.into())],
    })
}

/// Returns the person's proxy for an origin whose URL mxv does not know,
/// from the person's `http.proxy` and `http.<url>.proxy` keys `proxies` and
/// the environment. Only a plain `http.proxy` applies to every URL, and the
/// environment's proxy is known only when http and https share it.
fn unknown_origin(
    proxies: &[&Entry],
    environment: &impl Fn(&str) -> Result<Option<String>, Unknown>,
) -> Result<String, Unknown> {
    if proxies.iter().any(|entry| entry.key != "http.proxy") {
        return Err(Unknown);
    }
    if let Some(plain) = proxies.last() {
        return Ok(plain.value.clone());
    }
    let https = from_environment("https", environment)?;
    if https == from_environment("http", environment)? {
        Ok(https.unwrap_or_default())
    } else {
        Err(Unknown)
    }
}

/// Returns the proxy that git reads from the environment for a URL whose
/// scheme is `scheme`, `http` or `https`, or `None` when no variable names
/// one. For https git reads `https_proxy`, or else `HTTPS_PROXY`, and for
/// http it reads `http_proxy`; then it reads `all_proxy`, or else
/// `ALL_PROXY`. A variable set to an empty value counts as set and turns
/// proxying off. A variable that mxv could not read is [`Unknown`].
fn from_environment(
    scheme: &str,
    environment: &impl Fn(&str) -> Result<Option<String>, Unknown>,
) -> Result<Option<String>, Unknown> {
    let names: &[&str] = if scheme == "https" {
        &["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
    } else {
        &["http_proxy", "all_proxy", "ALL_PROXY"]
    };
    for name in names {
        if let Some(value) = environment(name)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

/// Reports whether curl contacts `host`, the host of a URL such as
/// `example.com` or `[::1]`, without a proxy, because `list`, the value of
/// `no_proxy` or `NO_PROXY`, names it. `list` is `*`, which names every
/// host, or names as [`names`] reads them. A name matches the host and
/// every host below it, whatever its case and a leading or trailing dot.
/// An IP address written without brackets matches the same address, and an
/// address with `/<bits>` matches every address whose first bits are the
/// same.
pub(super) fn excluded(host: &str, list: &str) -> bool {
    if list == "*" {
        return true;
    }
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host);
    let mut tokens = names(list).into_iter();
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return tokens
            .filter_map(|token| network::<Ipv4Addr>(token, 32))
            .any(|(network, bits)| {
                same_prefix(address.to_bits().into(), network.to_bits().into(), bits, 32)
            });
    }
    if let Ok(address) = host.parse::<Ipv6Addr>() {
        return tokens
            .filter_map(|token| network::<Ipv6Addr>(token, 128))
            .any(|(network, bits)| same_prefix(address.to_bits(), network.to_bits(), bits, 128));
    }
    tokens.any(|token| {
        let token = token.strip_prefix('.').unwrap_or(token);
        let token = token.strip_suffix('.').unwrap_or(token);
        !token.is_empty()
            && (host.eq_ignore_ascii_case(token)
                || host.len() > token.len()
                    && host
                        .get(host.len() - token.len() - 1..)
                        .and_then(|tail| tail.strip_prefix('.'))
                        .is_some_and(|tail| tail.eq_ignore_ascii_case(token)))
    })
}

/// Returns the names of `list` as curl 8 reads them: a name ends at a
/// comma, a space or a tab, spaces and tabs around a name are skipped, and
/// one comma or more separates it from the next. The first name that a
/// comma does not follow is the last that curl reads, so in `a.invalid
/// b.invalid` curl reads only `a.invalid`. A line break is a part of a name.
fn names(list: &str) -> Vec<&str> {
    let blank = |c: char| c == ' ' || c == '\t';
    let mut names = Vec::new();
    let mut rest = list;
    loop {
        rest = rest.trim_start_matches(blank);
        let end = rest
            .find(|c: char| blank(c) || c == ',')
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        if !name.is_empty() {
            names.push(name);
        }
        rest = after.trim_start_matches(blank);
        if !rest.starts_with(',') {
            return names;
        }
        rest = rest.trim_start_matches(',');
    }
}

/// Returns the address of `token`, such as `10.0.0.0/8` or `::1`, and
/// the number of its bits that a host must share, which is `most` when the
/// token names no bits, or `None` when `token` is not such an address.
fn network<A: std::str::FromStr>(token: &str, most: u32) -> Option<(A, u32)> {
    let (address, bits) = match token.split_once('/') {
        Some((address, bits)) => (address, bits.parse().ok()?),
        None => (token, most),
    };
    let bits = if bits == 0 { most } else { bits };
    (bits <= most).then_some(())?;
    Some((address.parse().ok()?, bits))
}

/// Reports whether the first `bits` of `width` bits of `a` and `b` are the
/// same.
fn same_prefix(a: u128, b: u128, bits: u32, width: u32) -> bool {
    let shift = width - bits;
    a.checked_shr(shift).unwrap_or(0) == b.checked_shr(shift).unwrap_or(0)
}

/// Returns `https` or `http` when `url` is a URL of that scheme, whatever
/// the case of its scheme, or `None` otherwise.
fn http_scheme(url: &str) -> Option<&'static str> {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    if lower.starts_with("https://") {
        Some("https")
    } else if lower.starts_with("http://") {
        Some("http")
    } else {
        None
    }
}

/// Reports whether `key` names a proxy for origin.
fn is_proxy(key: &str) -> bool {
    key == "remote.origin.proxy" || is_http_proxy(key)
}

/// Reports whether `key` is `http.proxy` or `http.<url>.proxy`.
fn is_http_proxy(key: &str) -> bool {
    key == "http.proxy"
        || key
            .strip_prefix("http.")
            .and_then(|rest| rest.strip_suffix(".proxy"))
            .is_some_and(|url| !url.is_empty())
}

/// The arguments of the command that lists a repository's config with the
/// scope of each entry, which [`entries`] reads.
const LIST_CONFIG: [&str; 4] = ["config", "--list", "--show-scope", "--null"];

/// A git directory that cannot exist, because `/dev/null` is not a
/// directory. A `git config` that names it reads no repository's config.
const NO_REPOSITORY: &str = "--git-dir=/dev/null/no-repository";

/// The arguments of the command that lists the person's own config, which
/// git reads with no repository, with the scope of each entry.
const LIST_PERSONS_CONFIG: [&str; 5] =
    [NO_REPOSITORY, "config", "--list", "--show-scope", "--null"];

/// The key under which [`variable`] asks git for a variable's value.
const VARIABLE_KEY: &str = "mxv.variable";

/// Returns the value of the variable `name` in the environment of the git
/// commands that mxv starts in `dir`, or `None` when it is not set, or
/// [`Unknown`] when git fails for another reason or takes too long. git's
/// `--config-env` reads it, and exits with status 128 and says that the
/// variable is missing when it is not set.
fn variable(dir: &Path, name: &str) -> Result<Option<String>, Unknown> {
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
fn listed<const N: usize>(dir: &Path, args: [&str; N]) -> Option<Vec<Entry>> {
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

/// Returns the options for the fetch of origin in `dir`, as the module docs
/// describe, or [`Unknown`] when mxv cannot tell the person's proxy. When
/// mxv cannot read the config, it reads the person's own config, which git
/// reads with no repository, and the fetch uses the proxy that the person
/// names for origin. In a checkout that is a git worktree, the `local`
/// scope is the person's own repository's config, so mxv counts it as the
/// person's, and when mxv cannot read it the fetch does not run.
pub(super) fn proxy(dir: &Path) -> Result<Proxy, Unknown> {
    let entries = match listed(dir, LIST_CONFIG) {
        Some(entries)
            if entries
                .iter()
                .any(|entry| entry.scope == Scope::Repository && is_proxy(&entry.key)) =>
        {
            if worktree(dir)? {
                of_a_worktree(entries)
            } else {
                entries
            }
        }
        Some(entries) => entries,
        None => {
            if worktree(dir)? {
                return Err(Unknown);
            }
            unread(listed(dir, LIST_PERSONS_CONFIG).ok_or(Unknown)?)
        }
    };
    overrides(
        &entries,
        || fetched_url(dir),
        |proxies, origin| url_match(dir, proxies, origin),
        |name| variable(dir, name),
    )
}

/// Reports whether the checkout `dir` is a git worktree of another
/// repository, whose git directory is not the directory that holds the
/// repository's config, or [`Unknown`] when git cannot tell.
fn worktree(dir: &Path) -> Result<bool, Unknown> {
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
fn fetched_url(dir: &Path) -> Option<String> {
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
fn url_match(dir: &Path, proxies: &[&Entry], origin: &str) -> Result<Option<String>, Unknown> {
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
