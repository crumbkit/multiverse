//! Reads a repository URL as a person or git's config writes it, and
//! refuses one that can carry a credential or that git reads differently.

use std::net::Ipv6Addr;
use std::path::PathBuf;

use super::{RepoUrl, RepoUrlError};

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

/// What reading a URL does with a password or another credential in its
/// user information.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Credential {
    /// Refuses the URL.
    Refuse,
    /// Removes it and keeps the URL.
    Remove,
}

/// Returns the URL that `text` names, treating a credential in its user
/// information as `credential` says.
pub(super) fn read(text: &str, credential: Credential) -> Result<RepoUrl, RepoUrlError> {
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
