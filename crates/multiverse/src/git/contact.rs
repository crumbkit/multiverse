//! The three git commands that contact an origin, and what mxv says when one
//! of them fails.
//!
//! git, ssh, curl and the origin's server each write to git's standard error
//! in words of their own, and any of them can quote the sign-in details of
//! the URL that git read, which need not be the URL that mxv read: git's
//! `insteadOf` setting can replace it. This module therefore never returns
//! that text. [`contact`] looks in it for the causes that mxv knows, and
//! [`Failed`] holds only which cause it found. Every word that an error then
//! prints is a constant of mxv, or the host or address of the
//! [`RepoUrl`], which holds no password.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use super::{FETCH_DEADLINE, Finished, signal, ssh};
use crate::error::{Error, SshRefusal};
use crate::printable::in_quotes;
use crate::repo_url::RepoUrl;

#[cfg(test)]
mod tests;

/// Why a contact with an origin failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    DiskFull,
    Locked,
    SharedNames,
    Moved,
    UnknownHost,
    TimedOut,
    Unreachable,
    Address,
    Certificate,
    SignIn,
    NoRepository,
    Closed,
    ServerFault,
    Unknown,
}

/// The words, in lower case, by which [`Cause::of`] knows each cause. The
/// first row that the text holds decides. Each is more than one word, so a
/// word of a host or a path does not name a cause. Words with an `…` name the
/// cause only as [`holds`] says.
const CAUSES: [(Cause, &[&str]); 13] = [
    (Cause::DiskFull, &["no space left on device"]),
    (Cause::Locked, &[".lock': file exists"]),
    (
        Cause::SharedNames,
        &["references that only differ in casing"],
    ),
    // git writes "error: cannot lock ref '<name>': is at <commit> but
    // expected <commit>". The whole line has to be there, because a second
    // fetch follows from it and other programs write such words too. The line
    // is no proof that git wrote it. A wrong match costs one more fetch from
    // the same place, and the result of that fetch counts.
    (
        Cause::Moved,
        &["error: cannot lock ref '…': is at …but expected"],
    ),
    (
        Cause::UnknownHost,
        &[
            "could not resolve host",
            "could not resolve proxy",
            "unable to look up",
        ],
    ),
    (
        Cause::TimedOut,
        &[
            "connection timed out",
            "operation timed out",
            "timed out after",
        ],
    ),
    (
        Cause::Unreachable,
        &[
            "connection refused",
            "connect to server",
            "failed to connect to",
            "unable to connect to",
            "network is unreachable",
            "no route to host",
        ],
    ),
    (Cause::Address, &["url rejected:"]),
    (
        Cause::Certificate,
        &[
            "certificate problem",
            "certificate verif",
            "no alternative certificate subject name",
            "ssl connect error",
            "tls connect error",
            "ssl_connect",
            "ssl routines",
        ],
    ),
    (
        Cause::SignIn,
        &[
            "permission denied (",
            "authentication failed",
            "could not read username",
            "could not read password",
            "invalid username or",
            "returned error: 401",
            "returned error: 403",
            "returned error: 407",
            "access denied",
        ],
    ),
    (
        Cause::NoRepository,
        &[
            "repository not found",
            "returned error: 404",
            "' not found",
            "does not appear to be a git repository",
            "does not exist",
            "repository not exported",
        ],
    ),
    (
        Cause::Closed,
        &[
            "connection closed",
            "connection reset",
            "hung up unexpectedly",
            "early eof",
        ],
    ),
    (Cause::ServerFault, &["returned error: 5"]),
];

/// Reports whether `stderr` holds `words`. Words with an `…` are the start of
/// one line and later parts of it, in their order.
fn holds(stderr: &str, words: &str) -> bool {
    let Some((start, parts)) = words.split_once('…') else {
        return stderr.contains(words);
    };
    stderr
        .lines()
        .filter_map(|line| line.strip_prefix(start))
        .any(|line| {
            parts
                .split('…')
                .try_fold(line, |rest, part| Some(rest.split_once(part)?.1))
                .is_some()
        })
}

impl Cause {
    /// Returns the cause that `stderr`, the standard error of a failed
    /// command, names.
    fn of(stderr: &str) -> Self {
        let stderr = stderr.to_ascii_lowercase();
        CAUSES
            .iter()
            .find(|(_, words)| words.iter().any(|word| holds(&stderr, word)))
            .map_or(Self::Unknown, |(cause, _)| *cause)
    }

    /// Returns the sentence that an error prints for the cause. `origin` is
    /// the origin's host, or `the origin` when mxv read none. `proxy` is the
    /// proxy that git contacted in place of the origin, when it used one.
    fn sentence(self, origin: &str, proxy: Option<&Proxy>) -> String {
        if let Some(proxy) = proxy {
            let named = match &proxy.host {
                Some(host) => format!(
                    "the proxy {host} that git's settings name for {origin}",
                    host = in_quotes(&host)
                ),
                None => format!("the proxy that git's settings or environment name for {origin}"),
            };
            match self {
                Self::UnknownHost => return format!("git could not find {named} by its name"),
                Self::TimedOut => return format!("{named} did not answer before git timed out"),
                Self::Unreachable => return format!("git could not connect to {named}"),
                Self::DiskFull
                | Self::Locked
                | Self::SharedNames
                | Self::Moved
                | Self::Address
                | Self::Certificate
                | Self::SignIn
                | Self::NoRepository
                | Self::Closed
                | Self::ServerFault
                | Self::Unknown => {}
            }
        }
        match self {
            Self::DiskFull => "the disk is full".to_owned(),
            Self::Locked => "git found a lock file held by another git command or left behind; when `pgrep -l git` lists no other git command, remove the file ending in .lock below the directory that the error names".to_owned(),
            Self::SharedNames => format!(
                "{origin} has branches or tags whose names differ only in letter case, and the file system of the mirror ignores case, so git cannot store both; rename or delete one of them at the origin"
            ),
            Self::Moved => format!(
                "git found its copy of a branch of {origin} at another commit than it expected; either another git command fetched at the same time, and the next fetch works, or two branches of {origin} have names that differ only in letter case, which the file system of this repository cannot keep apart"
            ),
            Self::UnknownHost => format!("git could not find {origin} by its name"),
            Self::TimedOut => format!("{origin} did not answer before git or ssh timed out"),
            Self::Unreachable => format!("git could not connect to {origin}"),
            Self::Address => format!("git could not read the address of {origin}"),
            Self::Certificate => format!("git could not make a secure connection to {origin}"),
            Self::SignIn => format!(
                "{origin} refused the sign-in details, or git does not have the sign-in details it needs; for an http or https origin, set them up in git's credential helper; for an ssh origin, run `ssh -G <HOST>` with the host of {origin} to see which agent ssh uses, check that this agent is unlocked and holds a key that {origin} accepts, and approve the agent's prompt if it shows one"
            ),
            Self::NoRepository => format!(
                "{origin} has no repository at this address that git may read; check the origin's address, and that your account on {origin} may read the repository"
            ),
            Self::Closed => format!("{origin} closed the connection early"),
            Self::ServerFault => format!("{origin} reported an error on its side"),
            Self::Unknown => format!(
                "git could not read from {origin} for a reason that mxv does not recognise. mxv does not print git's text, because it can hold sign-in details"
            ),
        }
    }
}

/// The words, in lower case, by which curl says that it could not reach
/// the proxy that git gave it, rather than the origin. curl 7 leaves them
/// out of some failures, so mxv also asks git which proxy it uses.
const PROXIED: [&str; 4] = ["over proxy", "resolve proxy", "from proxy", "proxy connect"];

/// A proxy that git contacted in place of an origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Proxy {
    /// The proxy's host, and its port when its address names one, as
    /// git's settings name it, or `None` when only curl's words showed
    /// that git used a proxy, such as one that an environment variable
    /// names.
    host: Option<String>,
}

impl Proxy {
    /// Returns the proxy of the address `address`, which git's settings
    /// name, such as `http://user:password@proxy.invalid:8080`. Its host
    /// holds no user name or password, and an address whose host holds a
    /// character other than letters, digits and `.-:[]_` names no host.
    pub(super) fn named(address: &str) -> Self {
        let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        let plain = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:[]_".contains(c));
        Self {
            host: plain.then(|| host.to_owned()),
        }
    }
}

/// What mxv knows about a command that contacted an origin and failed. It
/// holds none of the command's text.
#[derive(Debug)]
pub(super) struct Failed {
    /// The command's exit status, when it exited.
    pub(super) code: Option<i32>,
    /// The signal that ended the command, when one did.
    signal: Option<i32>,
    /// The refusal of ssh that the command's standard error named.
    refusal: Option<SshRefusal>,
    /// The cause that the command's standard error named.
    cause: Cause,
    /// Whether curl's words in the command's standard error say that git
    /// contacted a proxy.
    proxied: bool,
    /// The proxy that git's settings name for the origin, when git
    /// contacted it, which [`Failed::through`] gives.
    proxy: Option<Proxy>,
}

impl Failed {
    /// Returns what `finished`, a command that failed, says about its origin.
    fn of(finished: &Finished) -> Self {
        Self {
            code: finished.status.code(),
            signal: signal(finished.status),
            refusal: ssh::refusal(&finished.stderr),
            cause: Cause::of(&finished.stderr),
            proxied: proxied(&finished.stderr),
            proxy: None,
        }
    }

    /// Reports whether git reached the origin, as far as its words tell, and
    /// can have failed on the names of the references. git says that a lock
    /// file exists when two names need one, so such a failure and a lock file
    /// that is left over read the same.
    pub(super) const fn can_be_about_names(&self) -> bool {
        self.signal.is_none()
            && self.refusal.is_none()
            && matches!(self.cause, Cause::Locked | Cause::Moved | Cause::Unknown)
    }

    /// Reports whether git reached the origin and then found that a
    /// reference had moved since it read it, as when another git command
    /// fetches in the same repository at the same time.
    pub(super) const fn found_a_moved_reference(&self) -> bool {
        self.signal.is_none() && self.refusal.is_none() && matches!(self.cause, Cause::Moved)
    }

    /// Returns the failure, with `proxy` as the proxy that git's settings
    /// name for the origin.
    pub(super) fn through(self, proxy: Option<Proxy>) -> Self {
        Self { proxy, ..self }
    }

    /// Returns the failure of a contact with `url`, or with an origin that
    /// mxv could not read: the refusal of ssh, when the URL is an SSH URL,
    /// or else what `other` makes of the sentence that says why.
    pub(super) fn about(
        &self,
        url: Option<&RepoUrl>,
        other: impl FnOnce(String) -> Error,
    ) -> Error {
        if let (Some(url), Some(refusal)) = (url, self.refusal)
            && let Some(refused) = ssh::refused(url, refusal)
        {
            return refused;
        }
        let origin = match url {
            Some(RepoUrl::Remote {
                host,
                port: Some(port),
                ..
            }) => format!("{host}:{port}"),
            Some(RepoUrl::Remote { host, .. }) => host.clone(),
            Some(RepoUrl::Local { .. }) | None => "the origin".to_owned(),
        };
        // curl says "could not resolve proxy" for the proxy and "could not
        // resolve host" for the origin, so only its words tell which host
        // git could not find.
        let proxy = if self.cause == Cause::UnknownHost && !self.proxied {
            None
        } else {
            self.proxy
                .clone()
                .or_else(|| self.proxied.then_some(Proxy { host: None }))
        };
        other(match self.signal {
            Some(signal) => format!("git was ended by signal {signal}"),
            None => self.cause.sentence(&origin, proxy.as_ref()),
        })
    }
}

/// Reports whether `finished`, a git command that moves references and
/// contacts no origin, failed as [`Failed::found_a_moved_reference`] says.
pub(super) fn moved_a_reference(finished: &Finished) -> bool {
    !finished.status.success() && Failed::of(finished).found_a_moved_reference()
}

/// Reports whether `stderr` holds curl's words for a failure to reach a
/// proxy.
fn proxied(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    PROXIED.iter().any(|words| stderr.contains(words))
}

/// Runs `args`, a command that contacts an origin, in `dir` with `run`, and
/// returns its standard output, or what mxv knows about its failure. This is
/// the only function that runs such a command, and its standard error stays
/// here.
///
/// # Errors
///
/// Returns the failure to start git, or to see it finish in time.
pub(super) fn contact<I, S>(
    run: impl FnOnce(&Path, I, &'static str, Duration) -> Result<Finished, Error>,
    dir: &Path,
    args: I,
    operation: &'static str,
) -> Result<Result<String, Failed>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let finished = run(dir, args, operation, FETCH_DEADLINE)?;
    Ok(if finished.status.success() {
        Ok(finished.stdout)
    } else {
        Err(Failed::of(&finished))
    })
}
