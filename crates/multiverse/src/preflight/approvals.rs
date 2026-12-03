//! The approvals of `[secrets.*]` checks that a person gave at a
//! terminal, kept in mxv's state directory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::manifest::Secret;
use crate::store::{self, write_file_with};

/// The checks that a person approved, kept one per line as a JSON object
/// in a file of mxv's state directory. A current line holds
/// `"format":2`, a scope, the secret's name, the check command's words and
/// the secret's `sign_in`, and approves a check only when all four match
/// the manifest. The scope names the repositories that the workspace holds,
/// so an approval covers every workspace of those repositories that
/// declares the same secret with the same check and `sign_in`, and no
/// other repository, whose files the command may read. A line written
/// before approvals covered the `sign_in`, which has no format, a current
/// line that names no secret, a line of another format and a line that is
/// not JSON approve nothing, and a rewrite keeps every one of them that no
/// yes replaces.
#[derive(Clone, Debug)]
pub struct Approvals {
    /// The file, or `None` when mxv has no state directory, in which case
    /// nothing is approved.
    path: Option<PathBuf>,
    scope: String,
}

/// The lock file beside the approvals file, which a yes holds while it
/// reads and rewrites the file.
const LOCK_FILE: &str = "preflight-approved.lock";

/// The format of an approval line that covers a check and its `sign_in`.
const APPROVAL_FORMAT: u64 = 2;

/// An approval line as mxv reads it. A field that a line lacks reads as
/// `None`, and a line whose fields have other types does not parse.
#[derive(Deserialize)]
struct ReadLine {
    format: Option<u64>,
    scope: String,
    secret: Option<String>,
    check: Vec<String>,
    sign_in: Option<String>,
}

impl ReadLine {
    /// Reports whether the line names the secret `name`.
    fn names(&self, name: &str) -> bool {
        self.secret.as_deref() == Some(name)
    }

    /// Reports whether the line holds the check words of `secret`.
    fn checks(&self, secret: &Secret) -> bool {
        self.check == secret.check.words()
    }
}

/// An approval line as mxv writes it, in this order of fields.
#[derive(Serialize)]
struct WrittenLine<'a> {
    format: u64,
    scope: &'a str,
    secret: &'a str,
    check: &'a [String],
    sign_in: &'a str,
}

impl Approvals {
    /// Returns the approvals that `state`, mxv's state directory, holds for
    /// `scope`, which names the repositories of a workspace.
    #[must_use]
    pub fn in_state(state: &Path, scope: &str) -> Self {
        Self {
            path: Some(state.join("preflight-approved")),
            scope: scope.to_owned(),
        }
    }

    /// Returns approvals that cover nothing, for when mxv has no state
    /// directory.
    #[must_use]
    pub fn none() -> Self {
        Self {
            path: None,
            scope: String::new(),
        }
    }

    /// Reads the lines of the file as bytes, so a line that is not UTF-8
    /// is one line that approves nothing and a rewrite keeps it byte for
    /// byte. A missing file holds none.
    fn lines(&self) -> Result<Vec<Vec<u8>>, Error> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        match store::read(path) {
            Ok(bytes) => Ok(bytes
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(<[u8]>::to_vec)
                .collect()),
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(source) => Err(Error::StateUnreadable {
                path: path.clone(),
                source,
            }),
        }
    }

    /// Returns the line that `line` holds when it is of this scope, or
    /// `None` when it holds another scope or does not parse, which a line
    /// that is not UTF-8 does not.
    fn read_line(&self, line: &[u8]) -> Option<ReadLine> {
        serde_json::from_slice::<ReadLine>(line)
            .ok()
            .filter(|read| read.scope == self.scope)
    }

    /// Reports whether `line` approves the check and `sign_in` of the
    /// secret `name`.
    fn approves(&self, line: &[u8], name: &str, secret: &Secret) -> bool {
        self.read_line(line).is_some_and(|read| {
            read.format == Some(APPROVAL_FORMAT)
                && read.names(name)
                && read.checks(secret)
                && read.sign_in.as_ref() == Some(&secret.sign_in)
        })
    }

    /// Reports whether `line` is an approval of the check of `secret` that
    /// mxv wrote before an approval covered the `sign_in`.
    fn is_old(&self, line: &[u8], secret: &Secret) -> bool {
        self.read_line(line)
            .is_some_and(|read| read.format.is_none() && read.checks(secret))
    }

    /// Reports whether a yes for the secret `name` replaces `line`: a
    /// current line of this scope that names the secret, whatever its check
    /// and `sign_in`, or a line of this scope and the secret's check that
    /// names no secret, which is old or approves nothing.
    fn is_replaced(&self, line: &[u8], name: &str, secret: &Secret) -> bool {
        self.read_line(line).is_some_and(|read| {
            let known = read.format.is_none_or(|format| format == APPROVAL_FORMAT);
            known && (read.names(name) || (read.secret.is_none() && read.checks(secret)))
        })
    }

    fn line(&self, name: &str, secret: &Secret) -> Vec<u8> {
        serde_json::to_vec(&WrittenLine {
            format: APPROVAL_FORMAT,
            scope: &self.scope,
            secret: name,
            check: secret.check.words(),
            sign_in: &secret.sign_in,
        })
        .unwrap_or_default()
    }

    /// Reports whether a person approved the check command line of the
    /// secret `name` together with its `sign_in` for this scope. A file
    /// that cannot be read approves nothing.
    #[must_use]
    pub fn covers(&self, name: &str, secret: &Secret) -> bool {
        self.lines()
            .is_ok_and(|lines| lines.iter().any(|line| self.approves(line, name, secret)))
    }

    /// Reports whether the file holds an approval of the check of `secret`
    /// for this scope that mxv wrote before an approval covered the
    /// `sign_in`, which approves nothing, so mxv can say why it asks again.
    #[must_use]
    pub fn outdated(&self, secret: &Secret) -> bool {
        self.lines()
            .is_ok_and(|lines| lines.iter().any(|line| self.is_old(line, secret)))
    }

    /// Approves the check command line and `sign_in` of each of `secrets`,
    /// given by name, which are the secrets that a person was shown and
    /// answered yes to. It holds the lock file `preflight-approved.lock`
    /// beside the file while it reads and writes, so a yes in another
    /// workspace cannot write between the two. Each new line replaces every
    /// current line of this scope that names its secret, whatever its check
    /// and `sign_in`, so an earlier approved check or `sign_in` of the
    /// secret approves nothing and a manifest reverted to it asks again,
    /// and every old line of this scope and its check. Every other line,
    /// such as the approval of another secret with the same check, stays
    /// byte for byte.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another yes holds the lock for 5
    /// seconds, [`Error::StateUnreadable`] when the file exists and cannot
    /// be read, which keeps the earlier approvals, and [`Error::Unwritable`]
    /// when it or the lock cannot be written or mxv has no state directory.
    pub fn approve(&self, secrets: &[(&str, &Secret)]) -> Result<(), Error> {
        use std::io::Write as _;
        let Some(path) = &self.path else {
            return Err(Error::Unwritable {
                path: PathBuf::from("preflight-approved"),
                source: std::io::Error::other("mxv has no state directory"),
            });
        };
        let _lock = store::lock(&path.with_file_name(LOCK_FILE), store::LOCK_WAIT)?;
        let mut lines = self.lines()?;
        lines.retain(|line| {
            !secrets
                .iter()
                .any(|(name, secret)| self.is_replaced(line, name, secret))
        });
        for (name, secret) in secrets {
            let line = self.line(name, secret);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        write_file_with(path, 0o600, |file| {
            for line in &lines {
                file.write_all(line)
                    .and_then(|()| file.write_all(b"\n"))
                    .map_err(|source| Error::Unwritable {
                        path: path.clone(),
                        source,
                    })?;
            }
            Ok(())
        })
    }
}
