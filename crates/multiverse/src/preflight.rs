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

use crate::manifest::Secret;
use crate::process::{Ran, run_command};

mod approvals;
#[cfg(test)]
mod tests;

pub use approvals::Approvals;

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

/// Returns what makes `sign_in` unsafe to print, or `None` when nothing
/// does. mxv prints an approved `sign_in` raw inside backticks, for a
/// person or an agent to run, so a `sign_in` may hold only printable ASCII
/// (U+0020 to U+007E) other than the backtick, at most 200
/// characters, and no two spaces in a row. A control character can rewrite
/// what a terminal shows, a backtick ends the quotation, a character
/// outside ASCII, even a letter such as `é`, can be invisible, reorder its
/// neighbours or imitate another, such as a Cyrillic `а`, and a run of
/// spaces is a blank gap that can move the rest of the text out of sight.
/// Every admitted character other than the single space is visible, and
/// the cap keeps the text short enough to read whole; a 200-character
/// `sign_in` still wraps on a narrow terminal, and an apostrophe or a
/// double quote can still imitate where a quoted command ends. Whether a
/// character is refused reads no Unicode table, so every toolchain admits
/// the same ones; only the wording of the kind the problem names does.
pub(crate) fn sign_in_problem(sign_in: &str) -> Option<String> {
    const MAX: usize = 200;
    let Some(found) = sign_in
        .chars()
        .find(|found| *found == '`' || !matches!(found, ' '..='~'))
    else {
        // Every character is ASCII, so the length in bytes counts them.
        let length = sign_in.len();
        return if length > MAX {
            Some(format!(
                "{length} characters, more than the {MAX} a sign_in may hold, so that a person can read it whole"
            ))
        } else {
            sign_in
                .contains("  ")
                .then(|| "two spaces in a row, which can open a blank gap that moves the rest of the text out of sight".to_owned())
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
                let outcome = if approvals.covers(name, secret) {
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
