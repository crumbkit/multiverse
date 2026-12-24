//! The URL of a repository's origin, read once where it enters mxv.
//!
//! A person writes an origin to mxv in three places: `mxv new --repo`, the
//! `repo` key of a need and the `repo` key of a deployed table. Each is read
//! by [`RepoUrl::parse`], which refuses a URL that can carry a credential.
//! The origin of the person's own repository is read from git by
//! [`RepoUrl::from_remote`], which removes a password, because git already
//! keeps that URL in the repository's config. Both refuse a path that has a component
//! of the form `user:password@host`, such as a URL written without its scheme. No
//! [`RepoUrl`] read from a URL or the scp-like form holds a password, a query or a
//! fragment, so printing one shows no credential. A path is kept and printed as given.
//!
//! This module depends on the standard library only.

use std::fmt;
use std::net::Ipv6Addr;
use std::path::PathBuf;

#[cfg(test)]
mod tests;

/// The schemes of an SSH URL, whose user name selects the account on the
/// host and is kept.
const SSH_SCHEMES: [&str; 3] = ["ssh", "git+ssh", "ssh+git"];

/// The schemes of a hosted repository that mxv fetches from.
const REMOTE_SCHEMES: [&str; 6] = ["ssh", "git+ssh", "ssh+git", "git", "http", "https"];

/// The characters, beside ASCII letters and digits, that a host may hold.
const HOST_MARKS: &str = "._+-";

/// The characters, beside ASCII letters and digits, that a percent-encoded
/// SSH user name may hold once git has decoded it. ssh takes the text after the last
/// `@` as the host, so an `@` in the name moves nothing.
const USER_MARKS: &str = "@._+-";

/// The scheme of a repository on this machine.
const FILE_SCHEME: &str = "file";

/// The URL of a repository: a hosted repository, or a path on this machine.
///
/// The host is the one that git contacts for the URL, unless the person's git
/// or ssh configuration replaces it: `remote` refuses a URL whose host git
/// reads differently.
///
/// Its `Display` prints the URL as it was given, without the user
/// information of an http, https or git URL; an SSH URL and the scp-like
/// form keep their user name. No method returns the text it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoUrl {
    /// A hosted repository, such as `https://github.com/acme/app` or
    /// `git@github.com:acme/app.git`.
    Remote {
        /// The scheme as given, such as `https` or `HTTPS`, or `None` for
        /// git's scp-like form `user@host:path`.
        scheme: Option<String>,
        /// The user name of an SSH URL or of the scp-like form, such as
        /// `git`. An http, https or git URL has none.
        ssh_user: Option<String>,
        /// The host as given, such as `GitHub.com` or `[::1]`.
        host: String,
        /// The port as given, such as `2222`, when the URL names one.
        port: Option<String>,
        /// The path after the host and its `/` or `:`, such as
        /// `acme/app.git`.
        path: String,
    },
    /// A repository on this machine, named by a path or a `file://` URL.
    Local {
        /// `file` as given, such as `file` or `FILE`, for a `file://` URL, or
        /// `None` for a path.
        scheme: Option<String>,
        /// The path, which may be relative to the repository that names it.
        path: PathBuf,
    },
}

/// Why a text is not a repository URL that mxv takes. It holds no part of
/// the text, so a refusal never shows the credential it refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoUrlError {
    /// The URL holds user information that can be a credential: a user name
    /// or a password in an http, https or git URL, a password in an SSH URL
    /// or the scp-like form, or an `@` in its path, as another URL's
    /// credential written into the path gives. A path with a component of
    /// the form `user:password@host` counts. An encoded SSH user name that
    /// decodes to a character other than letters, digits and `@._+-`, and
    /// user information that makes git read another host, count too.
    UserInfo,
    /// The URL has a query or a fragment, which can carry a token.
    Query,
    /// The URL's scheme is not one mxv fetches from: ssh, git+ssh, ssh+git,
    /// git, http, https or file. git's `<transport>::<address>` form counts
    /// as another scheme.
    Scheme,
    /// The text or its host starts with `-`, which git would read as an
    /// option.
    Option,
    /// The URL names no host or no path of a repository.
    Malformed,
    /// The text holds a character that no repository origin holds.
    Character,
    /// The URL's port is not a number up to 65535, such as `99999`.
    Port,
    /// The URL's host is neither ASCII letters, digits and `._+-` nor an
    /// IPv6 address in brackets without a zone, so git could read it as
    /// another host. A host name that is not ASCII, an IPv6 address with a
    /// zone and a host with a `%` count.
    Host,
}

/// The origin of the person's own repository, as git's config holds it,
/// which mxv passes to git and prints only as its [`RepoUrl`].
///
/// It has no `Display`, and its `Debug` prints `GitRemote(..)`, because
/// the text may hold the password that git's config keeps.
#[derive(Clone, PartialEq, Eq)]
pub struct GitRemote {
    /// The URL without its password.
    url: RepoUrl,
    /// The text that git reads.
    text: String,
}

/// What reading a URL does with a password or another credential in its
/// user information.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Credential {
    /// Refuses the URL.
    Refuse,
    /// Removes it and keeps the URL.
    Remove,
}

impl RepoUrl {
    /// Returns the URL that `text`, written by a person to mxv, names.
    ///
    /// # Errors
    ///
    /// Returns [`RepoUrlError::UserInfo`] for a user name or password in an
    /// http, https or git URL, a password in an SSH URL or the scp-like
    /// form, user information that git reads as a part of the host, an
    /// `@` in the path, or a path with a component of the form
    /// `user:password@host`; [`RepoUrlError::Query`] for a query or a
    /// fragment; [`RepoUrlError::Scheme`] for any other scheme;
    /// [`RepoUrlError::Option`] for a text or host that starts with `-`;
    /// [`RepoUrlError::Malformed`] for a URL with no host or path;
    /// [`RepoUrlError::Port`] for a port that is not a number up to 65535;
    /// and [`RepoUrlError::Host`] for
    /// a host that is neither ASCII letters, digits and `._+-` nor a
    /// bracketed IPv6 address without a zone.
    pub fn parse(text: &str) -> Result<Self, RepoUrlError> {
        read(text, Credential::Refuse)
    }

    /// Returns the origin that git's config holds as `text`, for the
    /// person's own repository. A password, and the user name of an http or
    /// https URL, is left out of the [`RepoUrl`] and kept in the
    /// [`GitRemote`] that git reads.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RepoUrl::parse`] other than for user
    /// information, which an `@` in the path of a URL and a path with a
    /// component of the form `user:password@host` still give, as do user
    /// information that makes git read another host and any user
    /// information of a `git://` URL, which git reads as a part of the
    /// host.
    pub fn from_remote(text: &str) -> Result<GitRemote, RepoUrlError> {
        let text = text.trim();
        let url = read(text, Credential::Remove)?;
        Ok(GitRemote {
            url,
            text: text.to_owned(),
        })
    }
}

impl GitRemote {
    /// Returns the URL without its password, which is what mxv prints and
    /// records.
    #[must_use]
    pub const fn url(&self) -> &RepoUrl {
        &self.url
    }

    /// Returns the text that git reads, which may hold a password from the
    /// person's repository config. It goes only on git's command line,
    /// after `--` wherever git takes one.
    #[must_use]
    pub fn for_git(&self) -> &str {
        &self.text
    }

    /// Reports whether reading the origin left sign-in details, which may be
    /// a user name, a password or a token, out of its [`RepoUrl`], so the
    /// text that git reads differs from the text that [`GitRemote::url`]
    /// prints.
    #[must_use]
    pub fn dropped_password(&self) -> bool {
        self.url.to_string() != self.text
    }
}

impl From<RepoUrl> for GitRemote {
    /// Returns the remote that git reads as the text `url` prints.
    fn from(url: RepoUrl) -> Self {
        let text = url.to_string();
        Self { url, text }
    }
}

impl fmt::Debug for GitRemote {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GitRemote(..)")
    }
}

impl fmt::Display for RepoUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Remote {
                scheme,
                ssh_user,
                host,
                port,
                path,
            } => {
                if let Some(scheme) = scheme {
                    write!(formatter, "{scheme}://")?;
                }
                if let Some(user) = ssh_user {
                    write!(formatter, "{user}@")?;
                }
                formatter.write_str(host)?;
                if let Some(port) = port {
                    write!(formatter, ":{port}")?;
                }
                let separator = if scheme.is_some() { '/' } else { ':' };
                write!(formatter, "{separator}{path}")
            }
            Self::Local { scheme, path } => {
                if let Some(scheme) = scheme {
                    write!(formatter, "{scheme}://")?;
                }
                write!(formatter, "{}", path.display())
            }
        }
    }
}

impl fmt::Display for RepoUrlError {
    /// Writes what is wrong as a phrase that follows "a URL", such as "with
    /// a query or a fragment".
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UserInfo => "that holds a user name or a password",
            Self::Query => "with a query or a fragment",
            Self::Scheme => "whose scheme mxv does not fetch from",
            Self::Option => "that starts with `-`, which git would read as an option",
            Self::Malformed => "that names no host and path of a repository",
            Self::Character => "that holds a character that a repository origin cannot hold",
            Self::Port => "whose port is not a number from 0 to 65535",
            Self::Host => {
                "whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone"
            }
        })
    }
}

impl std::error::Error for RepoUrlError {}

/// Returns the URL that `text` names, treating a credential in its user
/// information as `credential` says.
fn read(text: &str, credential: Credential) -> Result<RepoUrl, RepoUrlError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(RepoUrlError::Malformed);
    }
    if text.starts_with('-') {
        return Err(RepoUrlError::Option);
    }
    if let Some((scheme, rest)) = text.split_once("://") {
        let lower = scheme.to_ascii_lowercase();
        if lower == FILE_SCHEME {
            return local(scheme, rest);
        }
        if !REMOTE_SCHEMES.contains(&lower.as_str()) {
            return Err(RepoUrlError::Scheme);
        }
        if text.contains(['?', '#']) {
            return Err(RepoUrlError::Query);
        }
        // A URL with no path still has its user information read, so a
        // password is refused before the URL is found to name no path.
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let ssh = SSH_SCHEMES.contains(&lower.as_str());
        return remote(Some(scheme), authority, path, ssh, credential);
    }
    if let Some((authority, path)) = scp_like(text) {
        // git reads `<transport>::<address>` as a remote helper.
        if path.starts_with(':') {
            return Err(RepoUrlError::Scheme);
        }
        if text.contains(['?', '#']) {
            return Err(RepoUrlError::Query);
        }
        return remote(None, authority, path, true, credential);
    }
    // git reads a text with a `:` before its first `/` as the scp-like
    // form, which needs a host before the `:`.
    if text.starts_with(':') {
        let authority = text.split('/').next().unwrap_or(text);
        return Err(if authority.contains('@') {
            RepoUrlError::UserInfo
        } else {
            RepoUrlError::Malformed
        });
    }
    if holds_sign_in(text) {
        return Err(RepoUrlError::UserInfo);
    }
    Ok(RepoUrl::Local {
        scheme: None,
        path: PathBuf::from(text),
    })
}

/// Reports whether a component of the path `text`, between two `/`, has
/// the form `user:password@host`: a `:`, and a host after the last `@`
/// that follows it. The user name may be empty, as in `:token@host`. A URL
/// written without its scheme, such as
/// `//someone:password@example.com/acme/app`, has one. A URL encodes a `/`
/// in a password, so the password and the host are in one component. A
/// component with an `@` and no `:` before it, such as `a@b`, has none.
pub(crate) fn holds_sign_in(text: &str) -> bool {
    text.split('/').any(|component| {
        component.split_once(':').is_some_and(|(_, rest)| {
            rest.rsplit_once('@')
                .is_some_and(|(_, host)| !host.is_empty())
        })
    })
}

/// Returns the `file://` URL whose scheme is `scheme` and whose path is
/// `rest`. git reads no host or user information in such a URL, so an `@`
/// in it can only be a credential written there.
fn local(scheme: &str, rest: &str) -> Result<RepoUrl, RepoUrlError> {
    if rest.contains(['?', '#']) {
        return Err(RepoUrlError::Query);
    }
    if rest.contains('@') {
        return Err(RepoUrlError::UserInfo);
    }
    if rest.is_empty() {
        return Err(RepoUrlError::Malformed);
    }
    Ok(RepoUrl::Local {
        scheme: Some(scheme.to_owned()),
        path: PathBuf::from(rest),
    })
}

/// Returns the hosted URL of `scheme`, `authority` and `path`. `ssh` says
/// whether a user name is kept.
///
/// This function is the one place that decides a URL's host, and the host
/// is the one that git contacts. git decodes an SSH or `git://` URL before
/// it splits it, takes a bracketed host after the first `@[`, and ends the
/// host at the first `/`. So the function takes only a host, a port and
/// user information that split the same way before and after that.
fn remote(
    scheme: Option<&str>,
    authority: &str,
    path: &str,
    ssh: bool,
    credential: Credential,
) -> Result<RepoUrl, RepoUrlError> {
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    // A bracketed host is checked inside its brackets, where git reads it,
    // and the host and user are checked as git decodes them, so `%2D` is a
    // `-`.
    if decoded(hostport).trim_start_matches('[').starts_with('-')
        || userinfo.is_some_and(|info| decoded(info).starts_with('-'))
    {
        return Err(RepoUrlError::Option);
    }
    // git decodes the path of an SSH or `git://` URL, so `%40` there is an
    // `@`.
    let split_by_git = ssh || scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("git"));
    if path.contains('@') || (split_by_git && decoded(path).contains('@')) {
        return Err(RepoUrlError::UserInfo);
    }
    // User information is read before the host, port and path, so a URL
    // that holds a password is refused as one even when it names no
    // repository.
    let ssh_user = match userinfo {
        None => None,
        Some(info) => {
            // git reads all of a `git://` URL's user information as a part
            // of its host, so such a URL never reaches the host that mxv
            // shows.
            if split_by_git && (!ssh || decoded(info).contains(['/', '[', ']'])) {
                return Err(RepoUrlError::UserInfo);
            }
            ssh_user(info, scheme.is_some(), ssh, credential)?
        }
    };
    let (host, port) = if scheme.is_some() {
        host_and_port(hostport)?
    } else {
        (hostport, None)
    };
    if host.is_empty() {
        return Err(RepoUrlError::Malformed);
    }
    if !is_host(host) {
        return Err(RepoUrlError::Host);
    }
    // git looks for the port after the first `:` outside brackets, so a
    // password there makes the port a part of the host's name.
    if split_by_git
        && port.is_some()
        && !host.starts_with('[')
        && userinfo.is_some_and(|info| decoded(info).contains(':'))
    {
        return Err(RepoUrlError::UserInfo);
    }
    if path.split('/').all(|part| part.is_empty() || part == ".") {
        return Err(RepoUrlError::Malformed);
    }
    Ok(RepoUrl::Remote {
        scheme: scheme.map(str::to_owned),
        ssh_user,
        host: host.to_owned(),
        port: port.map(str::to_owned),
        path: path.to_owned(),
    })
}

/// Reports whether `text` holds only ASCII letters, digits and `marks`.
fn is_plain(text: &str, marks: &str) -> bool {
    text.chars()
        .all(|character| character.is_ascii_alphanumeric() || marks.contains(character))
}

/// Reports whether git reads `host` as it is written: a name of letters,
/// digits and [`HOST_MARKS`], or an IPv6 address in brackets.
fn is_host(host: &str) -> bool {
    match host.strip_prefix('[') {
        Some(rest) => rest
            .strip_suffix(']')
            .is_some_and(|address| address.parse::<Ipv6Addr>().is_ok()),
        None => !host.is_empty() && is_plain(host, HOST_MARKS),
    }
}

/// Returns the user name that the user information `info` keeps: an SSH
/// user name, or none. A password, any user name of an http, https or git
/// URL, and an encoded user name that decodes to a character other than
/// letters, digits and [`USER_MARKS`], are refused or removed as
/// `credential` says. `decodes` says whether git decodes the URL, as it does
/// for every form but the scp-like one, where no `%` is taken. An encoded
/// user name that passes, such as `first.last%40example.com`, is kept as
/// written.
fn ssh_user(
    info: &str,
    decodes: bool,
    ssh: bool,
    credential: Credential,
) -> Result<Option<String>, RepoUrlError> {
    let (user, password) = match info.split_once(':') {
        Some((user, password)) => (user, Some(password)),
        None => (info, None),
    };
    let plain = !user.contains('%') || (decodes && is_plain(&decoded(user), USER_MARKS));
    if credential == Credential::Refuse && (!ssh || password.is_some() || !plain) {
        return Err(RepoUrlError::UserInfo);
    }
    Ok((ssh && !user.is_empty() && plain).then(|| user.to_owned()))
}

/// Returns `text` with each `%` and two hex digits replaced by the byte
/// they encode, as git decodes an SSH or `git://` URL. A `%` not
/// followed by two hex digits is kept, and bytes that are not UTF-8 are
/// replaced, which is enough for the checks of a `-` and an `@` that read
/// it.
pub(crate) fn decoded(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let pair = after
            .get(..2)
            .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit));
        let hex = pair
            .filter(|_| byte == b'%')
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        if let Some(decoded) = hex {
            out.push(decoded);
            rest = after.get(2..).unwrap_or_default();
        } else {
            out.push(byte);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Returns the host and the port of `hostport`, such as `github.com` and
/// `2222` for `github.com:2222`, or `[::1]` and `8443` for `[::1]:8443`.
fn host_and_port(hostport: &str) -> Result<(&str, Option<&str>), RepoUrlError> {
    let digits =
        |port: &str| port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok();
    if hostport.starts_with('[') {
        let end = hostport.find(']').ok_or(RepoUrlError::Malformed)?;
        let (host, rest) = hostport.split_at(end + 1);
        return match rest.strip_prefix(':') {
            None if rest.is_empty() => Ok((host, None)),
            Some(port) if digits(port) => Ok((host, Some(port))),
            Some(_) => Err(RepoUrlError::Port),
            None => Err(RepoUrlError::Malformed),
        };
    }
    match hostport.split_once(':') {
        None => Ok((hostport, None)),
        Some((host, port)) if digits(port) => Ok((host, Some(port))),
        Some(_) => Err(RepoUrlError::Port),
    }
}

/// Returns the authority and path of a URL in git's scp-like form, such as
/// `git@github.com:acme/app.git`, which has a `:` before its first `/`.
pub(crate) fn scp_like(url: &str) -> Option<(&str, &str)> {
    let colon = url.find(':')?;
    if url.find('/').is_some_and(|slash| slash < colon) {
        return None;
    }
    let (authority, path) = (url.get(..colon)?, url.get(colon + 1..)?);
    (!authority.is_empty()).then_some((authority, path))
}
