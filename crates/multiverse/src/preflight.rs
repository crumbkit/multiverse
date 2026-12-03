//! The credential preflight: it runs the `check` command of each secret
//! that a manifest declares and reports every secret that fails, with the
//! command that signs in.
//!
//! A check runs the real command that uses the credential, such as `aws
//! sts get-caller-identity` or an `op item list` of the vault that holds
//! the item, because a status command such as `op whoami` can say yes
//! while a read fails. An `op read` check prints the value and an `op item
//! get` check prints each field that is not of the concealed type, so a
//! manifest should use neither. The check's standard streams go to
//! nowhere, so a value that a check prints never reaches mxv, and the
//! report holds only names, outcomes and the sign-in command lines that
//! the manifest declares.
//!
//! A check is a command that a repository's manifest declares, so mxv runs
//! it only after a person approved that exact command line, together with
//! the secret's `sign_in`, at a terminal. [`Approvals`] keeps the approved
//! checks in mxv's state directory, and a check that no approval covers
//! reports [`Outcome::NotApproved`] without running. mxv quotes a
//! `sign_in` only from a check that ran, so only one that a person
//! approved.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::manifest::Secret;
use crate::process::{Ran, run_command};
use crate::store::{self, write_file_with};

#[cfg(test)]
mod tests;

/// How long a check may run before mxv stops it: 20 seconds. A check that
/// is still running then counts as missing, because it is most likely
/// waiting for a prompt.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(20);

/// What one check showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The command exited with 0.
    Works,
    /// The command exited with another code or a signal.
    Failed,
    /// The program could not be started.
    Unrunnable,
    /// The command was still running at the timeout, and mxv killed it.
    TimedOut,
    /// No person approved the command line, so mxv did not run it.
    NotApproved,
}

/// The checks that a person approved, kept one per line as a JSON object
/// in a file of mxv's state directory. A current line holds
/// `"format":2`, a scope, the check command's words and the
/// secret's `sign_in`, and approves a check only when all three match the
/// manifest. The scope names the repositories that the workspace holds, so
/// an approval covers every workspace of those repositories that declares
/// the same check and `sign_in`, and no other repository, whose files the
/// command may read. A line written before approvals covered the
/// `sign_in`, which has no format, a line of another format and a line
/// that is not JSON approve nothing, and a rewrite keeps them.
#[derive(Clone, Debug)]
pub struct Approvals {
    /// The file, or `None` when mxv has no state directory, in which case
    /// nothing is approved.
    path: Option<PathBuf>,
    scope: String,
}

/// The format of an approval line that covers a check and its `sign_in`.
const APPROVAL_FORMAT: u64 = 2;

/// An approval line as mxv reads it. A field that a line lacks reads as
/// `None`, and a line whose fields have other types does not parse.
#[derive(Deserialize)]
struct ReadLine {
    format: Option<u64>,
    scope: String,
    check: Vec<String>,
    sign_in: Option<String>,
}

/// An approval line as mxv writes it, in this order of fields.
#[derive(Serialize)]
struct WrittenLine<'a> {
    format: u64,
    scope: &'a str,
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

    /// Returns the line of this scope that `line` holds for the check of
    /// `secret`, or `None` when it holds another scope or check, or does
    /// not parse, which a line that is not UTF-8 does not.
    fn read_line(&self, line: &[u8], secret: &Secret) -> Option<ReadLine> {
        serde_json::from_slice::<ReadLine>(line)
            .ok()
            .filter(|read| read.scope == self.scope && read.check == secret.check.words())
    }

    /// Reports whether `line` approves the check and `sign_in` of `secret`.
    fn approves(&self, line: &[u8], secret: &Secret) -> bool {
        self.read_line(line, secret).is_some_and(|read| {
            read.format == Some(APPROVAL_FORMAT) && read.sign_in.as_ref() == Some(&secret.sign_in)
        })
    }

    /// Reports whether `line` is an approval of the check of `secret` that
    /// mxv wrote before an approval covered the `sign_in`.
    fn is_old(&self, line: &[u8], secret: &Secret) -> bool {
        self.read_line(line, secret)
            .is_some_and(|read| read.format.is_none())
    }

    /// Reports whether `line` is an old or current line of this scope and
    /// the check of `secret`, whatever its `sign_in`, which a yes replaces.
    fn is_replaced(&self, line: &[u8], secret: &Secret) -> bool {
        self.read_line(line, secret)
            .is_some_and(|read| read.format.is_none_or(|format| format == APPROVAL_FORMAT))
    }

    fn line(&self, secret: &Secret) -> Vec<u8> {
        serde_json::to_vec(&WrittenLine {
            format: APPROVAL_FORMAT,
            scope: &self.scope,
            check: secret.check.words(),
            sign_in: &secret.sign_in,
        })
        .unwrap_or_default()
    }

    /// Reports whether a person approved the check command line of `secret`
    /// together with its `sign_in` for this scope. A file that cannot be
    /// read approves nothing.
    #[must_use]
    pub fn covers(&self, secret: &Secret) -> bool {
        self.lines()
            .is_ok_and(|lines| lines.iter().any(|line| self.approves(line, secret)))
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
    /// which are every secret of a manifest. The new lines replace every
    /// old or current line of this scope and one of their checks, so an
    /// earlier approved `sign_in` approves nothing and a manifest reverted
    /// to it asks again. Every other line stays.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the file exists and cannot
    /// be read, which keeps the earlier approvals, and [`Error::Unwritable`]
    /// when it cannot be written or mxv has no state directory.
    pub fn approve(&self, secrets: &[&Secret]) -> Result<(), Error> {
        use std::io::Write as _;
        let Some(path) = &self.path else {
            return Err(Error::Unwritable {
                path: PathBuf::from("preflight-approved"),
                source: std::io::Error::other("mxv has no state directory"),
            });
        };
        let mut lines = self.lines()?;
        lines.retain(|line| !secrets.iter().any(|secret| self.is_replaced(line, secret)));
        for secret in secrets {
            let line = self.line(secret);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Unwritable {
                path: dir.to_path_buf(),
                source,
            })?;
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

/// Returns what makes `sign_in` unsafe to print, or `None` when nothing
/// does. mxv prints an approved `sign_in` raw inside backticks, for a
/// person or an agent to run, so a `sign_in` may hold only printable ASCII
/// (U+0020 to U+007E) other than the backtick, at most 200
/// characters, and no two spaces in a row. A control character can rewrite
/// what a terminal shows, a backtick ends the quotation, a character
/// outside ASCII, even a letter such as `é`, can be invisible, reorder its
/// neighbours or imitate another, such as a Cyrillic `а`, and a long line
/// or a run of spaces can push text onto a later terminal line. Whether a
/// character is refused reads no Unicode table, so every toolchain admits
/// the same ones; only the wording of the kind the problem names does.
pub(crate) fn sign_in_problem(sign_in: &str) -> Option<String> {
    const MAX: usize = 200;
    const PUSHES: &str = "which can push text onto a later terminal line";
    let Some(found) = sign_in
        .chars()
        .find(|found| *found == '`' || !matches!(found, ' '..='~'))
    else {
        // Every character is ASCII, so the length in bytes counts them.
        let length = sign_in.len();
        return if length > MAX {
            Some(format!(
                "{length} characters, more than the {MAX} a sign_in may hold, {PUSHES}"
            ))
        } else {
            sign_in
                .contains("  ")
                .then(|| format!("two spaces in a row, {PUSHES}"))
        };
    };
    let what = if found.is_control() {
        "a control character, which can rewrite what a terminal shows"
    } else if found == '`' {
        "a backtick, which ends the quotation that mxv prints a sign_in in"
    } else if found.is_whitespace() {
        "a space or line break other than U+0020, which looks like a plain space or breaks the line that mxv prints"
    } else {
        "a character outside printable ASCII, which can hide, reorder or imitate the text that mxv prints"
    };
    Some(format!("U+{:04X}, {what}", u32::from(found)))
}

/// One secret with what its check showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The secret's name.
    pub name: String,
    /// What the check showed.
    pub outcome: Outcome,
    /// The secret's `sign_in`, set only when the check ran, so a person
    /// approved it with the check, and did not work.
    pub sign_in: Option<String>,
}

/// The result of checking every secret of a workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preflight {
    /// Each secret, in name order.
    pub checked: Vec<Checked>,
}

impl Preflight {
    /// Runs the check of each of `secrets`, each in the directory beside
    /// its name, and returns what they showed. Each check may run for
    /// `timeout`, and a check that `approvals` does not cover does not run.
    #[must_use]
    pub fn run(
        secrets: &[(String, Secret, PathBuf)],
        approvals: &Approvals,
        timeout: Duration,
    ) -> Self {
        let checked = secrets
            .iter()
            .map(|(name, secret, dir)| {
                let outcome = if approvals.covers(secret) {
                    check(secret, dir, timeout)
                } else {
                    Outcome::NotApproved
                };
                let failed = !matches!(outcome, Outcome::Works | Outcome::NotApproved);
                Checked {
                    name: name.clone(),
                    outcome,
                    sign_in: failed.then(|| secret.sign_in.clone()),
                }
            })
            .collect();
        Self { checked }
    }

    /// Returns each secret whose check did not succeed.
    #[must_use]
    pub fn missing(&self) -> Vec<&Checked> {
        self.checked
            .iter()
            .filter(|checked| !matches!(checked.outcome, Outcome::Works | Outcome::NotApproved))
            .collect()
    }

    /// Returns each secret whose check did not run for want of approval.
    #[must_use]
    pub fn unapproved(&self) -> Vec<&Checked> {
        self.checked
            .iter()
            .filter(|checked| checked.outcome == Outcome::NotApproved)
            .collect()
    }

    /// Returns one message that quotes the `sign_in` of every check that
    /// failed, each with its `[secrets.*]` table, and names every check
    /// that needs approval, or `None` when every check worked. Only a
    /// check that ran failed, so each quoted `sign_in` is one that a person
    /// approved with its check.
    #[must_use]
    pub fn message(&self) -> Option<String> {
        let missing = self.missing();
        let unapproved = self.unapproved();
        let mut parts: Vec<String> = Vec::new();
        if !missing.is_empty() {
            let plural = if missing.len() == 1 {
                "sign-in is"
            } else {
                "sign-ins are"
            };
            let runs: Vec<String> = missing
                .iter()
                .map(|checked| match &checked.sign_in {
                    Some(sign_in) => format!("`{sign_in}` for `[secrets.{}]`", checked.name),
                    None => format!("the sign_in of `[secrets.{}]`", checked.name),
                })
                .collect();
            let runs = match runs.split_last() {
                Some((last, rest)) if !rest.is_empty() => {
                    format!("{} and {last}", rest.join(", "))
                }
                _ => runs.concat(),
            };
            parts.push(format!(
                "{} {plural} needed before work starts. Run {runs}, then run `mxv preflight` to check again",
                missing.len(),
            ));
        }
        if !unapproved.is_empty() {
            let names: Vec<&str> = unapproved
                .iter()
                .map(|checked| checked.name.as_str())
                .collect();
            parts.push(format!(
                "mxv did not run the check of {} because no one approved its command; run `mxv preflight` at a terminal to review and approve it",
                names.join(", ")
            ));
        }
        if parts.is_empty() {
            return None;
        }
        Some(parts.join(". "))
    }
}

/// Runs the check of `secret` in `dir` and returns what it showed.
fn check(secret: &Secret, dir: &Path, timeout: Duration) -> Outcome {
    match run_command(secret.check.words(), dir, timeout, false) {
        Ran::Exited { success: true, .. } => Outcome::Works,
        Ran::Exited { success: false, .. } => Outcome::Failed,
        Ran::Unstartable => Outcome::Unrunnable,
        Ran::TimedOut => Outcome::TimedOut,
    }
}
