//! The bare mirrors that the clones of workspaces borrow their objects
//! from.
//!
//! mxv keeps one bare mirror for each origin, in a directory that the
//! caller of [`Workspaces::with_mirrors`](crate::Workspaces::with_mirrors)
//! names. A mirror's path below that directory is its origin's
//! [`key`], so an `https` URL and an `ssh` URL of the same
//! repository share one mirror. Each workspace's checkout is a
//! `git clone --shared` of the mirror, which reads the mirror's objects
//! through `.git/objects/info/alternates` and writes its own objects into
//! its own `.git`. The mirror must therefore never lose an object: mxv
//! sets `gc.auto=0` and `gc.pruneExpire=never` on it, never runs `git gc`
//! or `git prune` in it, and never deletes it.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::repo_url::{GitRemote, RepoUrl, RepoUrlError, scp_like};

#[cfg(test)]
mod tests;

/// The name of the directory below the local data directory that holds
/// the mirrors of origins that are paths on this machine.
const LOCAL: &str = "local";

/// The origin of a person's repository, with a relative path made
/// absolute, and the path of its mirror below the mirror directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    /// The origin that git fetches from. A relative path is made absolute
    /// against the repository that names it, so it stays the same origin
    /// from the mirror and from each clone.
    pub(crate) url: GitRemote,
    /// The mirror's path below the mirror directory, such as
    /// `github.com/acme/app.git`.
    pub(crate) key: PathBuf,
}

impl Origin {
    /// Returns the origin `remote` of the repository at `repository`, or
    /// `None` when it names no repository path. Its key is the [`key`] of
    /// the text that `remote` prints, which leaves out the user name and
    /// password that [`key`] would leave out of the text that git reads.
    pub(crate) fn of(remote: GitRemote, repository: &Path) -> Option<Self> {
        let absolute = match remote.url() {
            RepoUrl::Local { scheme: None, path } if path.is_relative() => {
                Some(lexical(&repository.join(path)))
            }
            RepoUrl::Local { .. } | RepoUrl::Remote { .. } => None,
        };
        let remote = absolute.map_or(remote, |path| {
            GitRemote::from(RepoUrl::Local { scheme: None, path })
        });
        let key = key(&remote.url().to_string(), repository)?;
        Some(Self { url: remote, key })
    }
}

/// Returns the mirror's path below the mirror directory for the origin
/// `url` of the repository at `repository`, or `None` when the URL names no
/// repository path.
///
/// The key of a remote URL is its host in lower case, with its port
/// when the port is not the scheme's default, followed by its path,
/// ending in `.git`. A user name, a password and a scheme are left
/// out, so `https://github.com/acme/app`,
/// `git@github.com:acme/app.git` and
/// `ssh://git@github.com:22/acme/app` share the key
/// `github.com/acme/app.git`. The path keeps its case, because some
/// hosts tell `Acme/App` and `acme/app` apart.
///
/// A local path, or a `file://` URL, has the key `local/` followed by
/// its absolute path with each link resolved, and `.git` added to its
/// last component, so `/srv/app` and `/srv/app.git`, which are
/// different repositories, have mirrors of their own.
///
/// Each component is encoded as [`encoded`] describes, and a component
/// before the last that ends in `.git` or `.lock` has its last `.`
/// encoded too, so no key can leave the mirror directory, two
/// different URLs never share a key, and no mirror or mirror lock lies
/// inside another mirror's path.
pub(crate) fn key(url: &str, repository: &Path) -> Option<PathBuf> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if scheme.eq_ignore_ascii_case("file") {
            (None, resolved(Path::new(rest))?)
        } else {
            let (authority, path) = rest.split_once('/')?;
            (
                Some(host_of(authority, default_port(scheme))),
                path.to_owned(),
            )
        }
    } else if let Some((authority, path)) = scp_like(url) {
        (Some(host_of(authority, None)), path.to_owned())
    } else {
        (None, resolved(&lexical(&repository.join(url)))?)
    };
    let mut components: Vec<String> = path
        .split('/')
        .filter(|component| !component.is_empty() && *component != ".")
        .map(str::to_owned)
        .collect();
    let last = components.pop()?;
    let last = if host.is_some() {
        last.strip_suffix(".git").unwrap_or(&last).to_owned()
    } else {
        last
    };
    if last.is_empty() {
        return None;
    }
    let mut key = PathBuf::from(host.map_or_else(|| LOCAL.to_owned(), |host| encoded(&host)));
    for component in &components {
        key.push(directory(component));
    }
    key.push(format!("{}.git", encoded(&last)));
    Some(key)
}

/// The schemes of a URL whose origin has a key, because it names a hosted
/// repository: see [`RepoOrigin::origin_key`].
const HOSTED_SCHEMES: [&str; 4] = ["ssh", "git", "http", "https"];

/// An origin that a person names in place of a repository on this
/// machine, such as `--repo https://github.com/acme/dispatcher` or a
/// need's `repo`, which mxv fetches into its mirror and clones from there.
/// It prints as the person gave it, which [`RepoOrigin::parse`] has checked
/// holds no credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoOrigin {
    /// The URL that the text names, or, for the short form, the SSH URL
    /// that it is fetched from when its mirror records none.
    url: RepoUrl,
    /// The short form as the person gave it, such as
    /// `github.com/acme/dispatcher`, or `None` for a URL.
    short: Option<String>,
    /// The mirror's path below the mirror directory.
    key: PathBuf,
}

impl RepoOrigin {
    /// Returns the origin that `text` names. A text with `://`, or in git's
    /// scp-like form such as `git@github.com:acme/dispatcher.git`, is a URL,
    /// which [`RepoUrl::parse`] reads. A text whose first component holds a
    /// dot, such as `github.com/acme/dispatcher`, and that has at least two
    /// more components, is the short form, which is fetched from
    /// `ssh://git@<host>/<path>` unless its mirror records another URL. A
    /// text that names a directory on this machine is a path, which the
    /// caller checks first.
    ///
    /// # Errors
    ///
    /// Returns [`RepoUrlError::Malformed`] when `text` is neither a URL nor
    /// the short form, [`RepoUrlError::Character`] when it holds a
    /// backtick, which no hosted repository's name holds, the refusals of
    /// [`RepoUrl::parse`] for a URL, and
    /// [`RepoUrlError::Query`] or [`RepoUrlError::UserInfo`] for a short
    /// form with a `?`, a `#` or an `@`.
    pub fn parse(text: &str) -> Result<Self, RepoUrlError> {
        let given = text.trim();
        // A text that starts with `-` would reach git as an option.
        if given.starts_with('-') {
            return Err(RepoUrlError::Option);
        }
        if given.contains('`') {
            return Err(RepoUrlError::Character);
        }
        let (url, short) = if given.contains("://") || scp_like(given).is_some() {
            (RepoUrl::parse(given)?, None)
        } else {
            let (host, path) = given.split_once('/').ok_or(RepoUrlError::Malformed)?;
            let components: Vec<&str> = path.split('/').collect();
            let host_like = host.contains('.')
                && !host.starts_with('.')
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-');
            if !host_like
                || components.len() < 2
                || components.iter().any(|component| component.is_empty())
            {
                return Err(RepoUrlError::Malformed);
            }
            let url = format!("ssh://git@{}/{path}", host.to_ascii_lowercase());
            (RepoUrl::parse(&url)?, Some(given.to_owned()))
        };
        let key = key(&url.to_string(), Path::new("/")).ok_or(RepoUrlError::Malformed)?;
        Ok(Self { url, short, key })
    }

    /// Returns the name of the checkout's folder: the last component of the
    /// origin's path without `.git`, or `None` when that is empty.
    #[must_use]
    pub fn folder(&self) -> Option<String> {
        let url = self.url.to_string();
        let path = scp_like(&url)
            .filter(|_| !url.contains("://"))
            .map_or(url.as_str(), |(_, path)| path);
        let last = path.trim_end_matches('/').rsplit('/').next()?;
        let name = last.strip_suffix(".git").unwrap_or(last);
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// Returns the mirror's path below the mirror directory.
    pub(crate) fn key(&self) -> &Path {
        &self.key
    }

    /// Returns the origin's key, which names one repository whatever URL
    /// spells it: the mirror's path below the mirror directory without its
    /// last `.git`, such as `github.com/acme/dispatcher` for
    /// `https://github.com/acme/dispatcher.git` and for
    /// `git@github.com:acme/dispatcher.git`. It holds no scheme or user
    /// name.
    ///
    /// The origin has no key, and this returns `None`, when its URL names
    /// no hosted repository: a scheme other than ssh, git, http and https,
    /// such as `file://`; or a path that holds `:`, `;` or `%`, as a path
    /// parameter or an escaped character gives.
    #[must_use]
    pub fn origin_key(&self) -> Option<String> {
        let url = self.url.to_string();
        let path = match url.split_once("://") {
            Some((scheme, rest)) => {
                if !HOSTED_SCHEMES
                    .iter()
                    .any(|hosted| scheme.eq_ignore_ascii_case(hosted))
                {
                    return None;
                }
                rest.split_once('/').map_or("", |(_, path)| path)
            }
            None => scp_like(&url).map_or("", |(_, path)| path),
        };
        if path.contains(['@', ':', ';', '%']) {
            return None;
        }
        let key = self.key.to_string_lossy();
        Some(key.strip_suffix(".git").unwrap_or(&key).to_owned())
    }

    /// Returns the URL to fetch: the URL that the person gave, or, for the
    /// short form, `recorded`, the URL that the mirror's config records from
    /// its last fetch, with its SSH user name, or else the SSH URL of the
    /// host and path. A recorded URL that [`RepoUrl::parse`] refuses is
    /// passed over.
    pub(crate) fn url(&self, recorded: Option<String>) -> RepoUrl {
        if self.short.is_none() {
            return self.url.clone();
        }
        recorded
            .and_then(|recorded| RepoUrl::parse(&recorded).ok())
            .unwrap_or_else(|| self.url.clone())
    }
}

impl fmt::Display for RepoOrigin {
    /// Writes the origin as the person gave it: the short form, or the
    /// URL, which holds no password, query or fragment.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.short {
            Some(short) => formatter.write_str(short),
            None => write!(formatter, "{}", self.url),
        }
    }
}

/// Returns `text` with the user name and password of each `scheme://`
/// URL in it left out, such as `https://example.com/app.git` for
/// `https://someone:token@example.com/app.git`. mxv applies it to free
/// text that may quote a URL, such as git's standard error, which no
/// [`RepoUrl`] holds. A login without a scheme that holds a password, such
/// as `someone:token@example.com`, is left out in the same way. A URL in
/// git's scp-like form, such as `git@github.com:acme/app`, is left as it is.
pub(crate) fn redacted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("://") {
        let (before, after) = rest.split_at(index + 3);
        out.push_str(&without_logins(before));
        let end = after
            .find(|character: char| {
                character == '/'
                    || character.is_whitespace()
                    || character == '\''
                    || character == '"'
            })
            .unwrap_or(after.len());
        let authority = after.get(..end).unwrap_or_default();
        match authority.rfind('@') {
            Some(at) => out.push_str(authority.get(at + 1..).unwrap_or_default()),
            None => out.push_str(authority),
        }
        rest = after.get(end..).unwrap_or_default();
    }
    out.push_str(&without_logins(rest));
    out
}

/// Returns `text`, which holds no URL with a scheme before its last word,
/// with `user:password@` left out of each word that starts with it. The
/// words end at white space and at quotes. A word with a `/` before the `@`
/// is a path, and one with an `@` before its first `:` is an scp-like URL or
/// a user name and a host, so both stay.
fn without_logins(text: &str) -> String {
    text.split_inclusive(|character: char| character.is_whitespace() || "'\"".contains(character))
        .map(|word| {
            let Some((login, host)) = word.rsplit_once('@') else {
                return word;
            };
            let user = login.split(['@', '/']).next().unwrap_or_default();
            if user.contains(':') && !login.contains('/') {
                host
            } else {
                word
            }
        })
        .collect()
}

/// Returns the host of `authority` in lower case, without its user name
/// and password, and without its port when the port is `default`.
fn host_of(authority: &str, default: Option<&str>) -> String {
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_ascii_lowercase();
    match (host.rsplit_once(':'), default) {
        (Some((name, port)), Some(default)) if port == default => name.to_owned(),
        _ => host,
    }
}

/// Returns the port that a URL with `scheme` uses when it names none.
fn default_port(scheme: &str) -> Option<&'static str> {
    match scheme.to_ascii_lowercase().as_str() {
        "ssh" | "git+ssh" | "ssh+git" => Some("22"),
        "https" => Some("443"),
        "http" => Some("80"),
        "git" => Some("9418"),
        _ => None,
    }
}

/// Returns `path` with each link resolved when it exists, or as its text
/// says when it does not, as text.
fn resolved(path: &Path) -> Option<String> {
    let path = path.canonicalize().unwrap_or_else(|_| lexical(path));
    path.to_str().map(str::to_owned)
}

/// Returns `component`, a directory above a mirror, encoded as
/// [`encoded`] describes, with the last `.` of a `.git` or `.lock` ending
/// encoded as well, so the directory is never a mirror or a mirror's
/// lock.
pub(crate) fn directory(component: &str) -> String {
    let text = encoded(component);
    for ending in [".git", ".lock"] {
        if let Some(stem) = text.strip_suffix(ending) {
            return format!("{stem}%2E{}", ending.get(1..).unwrap_or_default());
        }
    }
    text
}

/// Returns `path` with each `.` and `..` component resolved by its text,
/// as git resolves a relative origin path against the repository.
fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                resolved.push(other)
            }
        }
    }
    resolved
}

/// Returns `component` as one safe path component: each byte other than an
/// ASCII letter, a digit, `-`, `_` and `.` becomes `%` and two hex digits,
/// as does a `.` at the start, so the component is never `.`, `..` or a
/// hidden name, and the encoding has one result for each input.
fn encoded(component: &str) -> String {
    let mut text = String::new();
    for (index, byte) in component.bytes().enumerate() {
        let plain = byte.is_ascii_alphanumeric()
            || byte == b'-'
            || byte == b'_'
            || (byte == b'.' && index > 0);
        if plain {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

/// Returns when the mirror at `mirror` last fetched from its origin, from the
/// modification time of its `FETCH_HEAD`, or `None` when the mirror has never
/// fetched or is gone. Verbs that read the mirror's copy of origin's
/// references report this, because they fetch nothing themselves.
pub(crate) fn fetched_at(mirror: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(mirror.join("FETCH_HEAD"))
        .and_then(|metadata| metadata.modified())
        .ok()
}
