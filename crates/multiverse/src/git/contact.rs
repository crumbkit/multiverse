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
use crate::repo_url::RepoUrl;

#[cfg(test)]
mod tests;

/// Why a contact with an origin failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    DiskFull,
    Locked,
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
/// word of a host or a path does not name a cause.
const CAUSES: [(Cause, &[&str]); 11] = [
    (Cause::DiskFull, &["no space left on device"]),
    (Cause::Locked, &[".lock': file exists"]),
    (
        Cause::UnknownHost,
        &["could not resolve host", "unable to look up"],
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

impl Cause {
    /// Returns the cause that `stderr`, the standard error of a failed
    /// command, names.
    fn of(stderr: &str) -> Self {
        let stderr = stderr.to_ascii_lowercase();
        CAUSES
            .iter()
            .find(|(_, words)| words.iter().any(|word| stderr.contains(word)))
            .map_or(Self::Unknown, |(cause, _)| *cause)
    }

    /// Returns the sentence that an error prints for the cause. `origin` is
    /// the origin's host, or `the origin` when mxv read none.
    fn sentence(self, origin: &str) -> String {
        match self {
            Self::DiskFull => "the disk is full".to_owned(),
            Self::Locked => "git found a lock file held by another git command or left behind; when `pgrep -l git` lists no other git command, remove the file ending in .lock below the directory that the error names".to_owned(),
            Self::UnknownHost => format!("git could not find {origin} by its name"),
            Self::TimedOut => format!("{origin} did not answer before git or ssh timed out"),
            Self::Unreachable => format!("git could not connect to {origin}"),
            Self::Address => format!("git could not read the address of {origin}"),
            Self::Certificate => format!("git could not make a secure connection to {origin}"),
            Self::SignIn => format!(
                "{origin} refused the sign-in details, or git does not have the sign-in details it needs; set them up in git's credential helper for an http or https origin, or load a key that {origin} accepts with `ssh-add` for an ssh origin"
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
}

impl Failed {
    /// Returns what `finished`, a command that failed, says about its origin.
    fn of(finished: &Finished) -> Self {
        Self {
            code: finished.status.code(),
            signal: signal(finished.status),
            refusal: ssh::refusal(&finished.stderr),
            cause: Cause::of(&finished.stderr),
        }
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
        other(match self.signal {
            Some(signal) => format!("git was ended by signal {signal}"),
            None => self.cause.sentence(&origin),
        })
    }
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
