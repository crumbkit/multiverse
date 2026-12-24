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
//!
//! A table that names a source has no check or `sign_in` of a repository's:
//! [`Preflight::with_sources`] runs mxv's own check of the source, such as
//! `gh auth status`, with no approval, and quotes mxv's own sign-in, or for
//! a variable of mxv's environment checks only that it is set.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::clock;
use crate::host_binary::find_program;
use crate::manifest::{HostSource, Secret};
use crate::paths::lexical;
use crate::phase_plan::CallerEnvironment;
use crate::process::{Printed, Ran, read_printed, run_command};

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
    /// mxv found the program of its own check of a source table on no
    /// absolute directory of `PATH`, so it did not run.
    NotFound,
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
    /// approved it with the check, and did not work. For a table with a
    /// source it is mxv's own sign-in, and `None` for a variable.
    pub sign_in: Option<String>,
    /// The table's source, when it names one, whose check is mxv's own.
    pub source: Option<HostSource>,
    /// The folder of the checkout whose own manifest names a source
    /// table, or `None` for the workspace manifest's table and for a table
    /// with a check.
    pub checkout: Option<String>,
    /// The manifest file that names a source table, or `None` for a table
    /// with a check.
    pub file: Option<PathBuf>,
}

impl Checked {
    /// Returns the host of a `github-login` source other than github.com,
    /// which a repository's manifest chose, so that the person can judge
    /// the host before signing in to it, or `None`.
    #[must_use]
    pub fn chosen_host(&self) -> Option<&str> {
        match &self.source {
            Some(HostSource::GithubLogin { host }) if host != "github.com" => Some(host),
            _ => None,
        }
    }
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
                    source: None,
                    checkout: None,
                    file: None,
                }
            })
            .collect();
        Self { checked }
    }

    /// Returns the report with a row for each of `sources`, a table that
    /// names a source with the manifest file that names it, in name order
    /// with the rest. It runs mxv's own check
    /// of each source from `caller`'s `PATH`, for at most `timeout`, or for
    /// a variable checks that `caller` sets it. A program that is on no
    /// absolute directory of `PATH`, as an executable file, is not found
    /// and does not start; a relative directory is skipped, so a
    /// repository's own `bin/gh` never runs. These checks need no grant,
    /// because they print no value to mxv.
    #[must_use]
    pub fn with_sources(
        mut self,
        sources: &[(String, HostSource, PathBuf)],
        workspace: &Path,
        caller: &CallerEnvironment,
        timeout: Duration,
    ) -> Self {
        // Several tables can read one profile, host or variable, whose
        // check runs once.
        let mut known: Vec<(&HostSource, Outcome)> = Vec::new();
        for (name, source, file) in sources {
            let dir = file.parent().unwrap_or(file);
            let seen = known
                .iter()
                .find(|(other, _)| {
                    other.check() == source.check() && other.reads() == source.reads()
                })
                .map(|(_, outcome)| *outcome);
            let outcome = seen.unwrap_or_else(|| check_source(source, caller, timeout));
            known.push((source, outcome));
            self.checked.push(Checked {
                name: name.clone(),
                outcome,
                sign_in: (outcome != Outcome::Works)
                    .then(|| source.sign_in())
                    .flatten(),
                source: Some(source.clone()),
                checkout: (lexical(dir) != lexical(workspace))
                    .then(|| {
                        dir.file_name()
                            .map(|folder| folder.to_string_lossy().into_owned())
                    })
                    .flatten(),
                file: Some(file.clone()),
            });
        }
        self.checked.sort_by(|a, b| a.name.cmp(&b.name));
        self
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
            // One profile or host that several tables read needs one
            // sign-in, so each action counts once.
            let mut runs: Vec<String> = Vec::new();
            let mut sets: Vec<String> = Vec::new();
            for checked in &missing {
                let (list, action) = match (&checked.source, &checked.sign_in) {
                    (Some(HostSource::Env { variable }), _) => (&mut sets, variable.clone()),
                    (Some(source), Some(sign_in)) if checked.outcome == Outcome::NotFound => {
                        let (program, tool) = source.program().unwrap_or(("", ""));
                        (
                            &mut runs,
                            format!("`{sign_in}` after you install {tool}, `{program}`"),
                        )
                    }
                    (Some(_), Some(sign_in)) => match checked.chosen_host() {
                        Some(_) => (
                            &mut runs,
                            format!("`{sign_in}` for the host that a repository chose"),
                        ),
                        None => (&mut runs, format!("`{sign_in}`")),
                    },
                    (_, Some(sign_in)) => (
                        &mut runs,
                        format!("`{sign_in}` for `[secrets.{}]`", checked.name),
                    ),
                    (_, None) => (
                        &mut runs,
                        format!("the sign_in of `[secrets.{}]`", checked.name),
                    ),
                };
                if !list.contains(&action) {
                    list.push(action);
                }
            }
            let count = runs.len() + sets.len();
            let plural = if count == 1 {
                "sign-in is"
            } else {
                "sign-ins are"
            };
            let mut clauses = Vec::new();
            if !runs.is_empty() {
                clauses.push(format!("Run {}", and_list(&runs)));
            }
            if !sets.is_empty() {
                let verb = if runs.is_empty() { "Set" } else { "set" };
                clauses.push(format!("{verb} {}", and_list(&sets)));
            }
            parts.push(format!(
                "{count} {plural} needed before work starts. {}, then run `mxv preflight` to check again",
                clauses.join(" and "),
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

/// Runs mxv's own check of `source` for at most `timeout`, with its
/// program found on `caller`'s `PATH` and run as a source's read runs, at
/// the root with only the absolute directories of `PATH`, or checks that
/// `caller` sets a variable, and returns what it showed.
fn check_source(source: &HostSource, caller: &CallerEnvironment, timeout: Duration) -> Outcome {
    let Some(check) = source.check() else {
        let set = caller
            .variable(source.reads())
            .is_some_and(|value| !value.is_empty());
        return if set { Outcome::Works } else { Outcome::Failed };
    };
    let Some((program, arguments)) = check.words().split_first() else {
        return Outcome::Unrunnable;
    };
    let Some(found) = find_program(&caller.path_dirs(), program) else {
        return Outcome::NotFound;
    };
    let deadline = clock::now() + timeout;
    let env = caller.for_source_program(source.withheld_variables());
    match read_printed(&found, arguments, &env, deadline) {
        Printed::Output(_) => Outcome::Works,
        Printed::Failed => Outcome::Failed,
        Printed::Unstartable => Outcome::Unrunnable,
        Printed::TimedOut => Outcome::TimedOut,
    }
}

/// Returns `items` joined with commas, and `and` before the last.
fn and_list(items: &[String]) -> String {
    match items.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => items.concat(),
    }
}

/// Runs the check of `secret` in `dir` and returns what it showed.
fn check(secret: &Secret, dir: &Path, timeout: Duration) -> Outcome {
    ran(run_command(secret.check.words(), dir, timeout, false))
}

/// Returns what a check that ran as `ran` showed.
fn ran(ran: Ran) -> Outcome {
    match ran {
        Ran::Exited { success: true, .. } => Outcome::Works,
        Ran::Exited { success: false, .. } => Outcome::Failed,
        Ran::Unstartable => Outcome::Unrunnable,
        Ran::TimedOut => Outcome::TimedOut,
    }
}
