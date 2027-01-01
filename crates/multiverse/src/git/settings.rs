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
//! proxy, and curl contacts a host that it lists directly.
//! [`excluded`](excluded()) reads the list as curl does, so the proxy that mxv's message names is
//! one that git contacted.
//!
//! The rest of the clone's config, such as its hooks and the programs that
//! it names for git to run, applies to mxv's git commands in the clone as
//! it applies to every git command there.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::Duration;

use super::{Finished, LOCAL_DEADLINE, MOST_LISTING_BYTES, contact, run_with, trimmed};
use crate::error::Error;
use crate::repo_url::RepoUrl;

mod config;
mod excluded;
#[cfg(test)]
mod tests;

use config::{
    Entry, LIST_CONFIG, LIST_PERSONS_CONFIG, Scope, fetched_url, listed, of_a_worktree, unread,
    url_match, variable, worktree,
};
use excluded::excluded;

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
        run_with(dir, args, &env, operation, deadline, MOST_LISTING_BYTES)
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
