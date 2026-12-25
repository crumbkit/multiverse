//! Asks a person to approve a check command and its `sign_in`, and records
//! a yes.

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Call, Code, Failure, Field, Recovery, Run, Then};
use multiverse::{Approvals, Secret, Workspace, each_in_quotes, in_quotes};

use super::Checkable;
use crate::environment::Environment;
use crate::failures::{MxvFailure, WORKSPACE_BUSY, shown};
use crate::question::ending::{self, Screen};
use crate::question::seen;

/// Lists the check commands and `sign_in`s that no approval covers and
/// asks the person at the terminal whether mxv may run the checks and
/// print the `sign_in`s, and records a yes. Without a terminal, with
/// `--no-input`, or when a coding agent runs mxv, it asks nothing and
/// approves nothing. Each command prints as a list of its quoted words and
/// each `sign_in` as a quoted string, so escape characters and the
/// boundaries between words show.
pub(super) fn approve_first(
    output: &mut Run,
    environment: &Environment,
    workspace: &Workspace,
    secrets: &[Checkable],
) -> Result<(), crumbkit::Error> {
    if output.no_input() || !crate::person_can_answer() {
        return Ok(());
    }
    let approvals = Approvals::in_state(&environment.state()?, &workspace.approval_scope());
    let name = workspace.name.as_str();
    ask_and_approve(&approvals, crate::screen(), name, secrets, |text| {
        crate::ask(output, text)
    })?;
    Ok(())
}

/// Lists the secrets of `secrets`, which `workspace` declares, whose check and `sign_in` `approvals`
/// does not cover, puts the question to `ask`, and records a yes.
pub(super) fn ask_and_approve(
    approvals: &Approvals,
    screen: Screen,
    workspace: &str,
    secrets: &[Checkable],
    ask: impl FnOnce(&str) -> bool,
) -> Result<(), crumbkit::Error> {
    let new: Vec<&Checkable> = secrets
        .iter()
        .filter(|(name, secret, _)| !approvals.covers(name, secret))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    let outdated: Vec<&str> = new
        .iter()
        .filter(|(_, secret, _)| approvals.outdated(secret))
        .map(|(name, _, _)| name.as_str())
        .collect();
    let text = approval_prompt(
        screen,
        &outdated,
        new.iter().map(|(name, secret, _)| {
            (name.as_str(), secret.check.words(), secret.sign_in.as_str())
        }),
    );
    if ask(&text) {
        // Only the secrets the prompt listed. The approval of every other
        // secret stays as the file holds it when the yes is written, so a
        // yes never writes back a sign_in that a yes in another workspace
        // replaced while this prompt waited.
        let listed: Vec<(&str, &Secret)> = new
            .iter()
            .map(|(name, secret, _)| (name.as_str(), secret))
            .collect();
        approvals
            .approve(&listed)
            .map_err(|error| approval_failure(error, workspace))?;
    }
    Ok(())
}

/// Returns the failure of a yes whose approvals `approve` could not write.
pub(super) fn approval_failure(error: multiverse::Error, workspace: &str) -> crumbkit::Error {
    if let multiverse::Error::Busy { path } = &error {
        return crumbkit::Error::from(ApprovalsBusy {
            path: path.clone(),
            workspace: workspace.to_owned(),
        });
    }
    crumbkit::Error::from(MxvFailure::from(error))
}

/// A yes that found the lock of the approvals file held for all of the
/// lock wait, so it recorded nothing. The lock is one for the whole
/// machine, so its holder is another `mxv preflight` answer, perhaps in
/// another workspace, and the recovery names that command and not the
/// workspace lock's.
#[derive(Debug)]
pub(crate) struct ApprovalsBusy {
    /// The approvals file's lock file.
    pub(crate) path: PathBuf,
    /// The workspace whose checks the person approved.
    pub(crate) workspace: String,
}

impl Failure for ApprovalsBusy {
    fn code(&self) -> Code<'_> {
        WORKSPACE_BUSY
    }

    fn recovery(&self) -> Recovery {
        Recovery::after(
            format!(
                "once the other answer is written, let a person at a terminal read and answer the question, because the command asks that person to approve each check and each sign_in that the workspace {} declares, for every workspace of the same repositories that declares the same secret with them",
                self.workspace
            ),
            Then::Terminal(Call::new(&["preflight"]).value("workspace", &self.workspace)),
        )
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![Field::new("path", shown(&self.path))]
    }
}

impl fmt::Display for ApprovalsBusy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "another `mxv preflight` holds the lock {} on the file of approved checks, so mxv recorded no approval",
            seen(&self.path)
        )
    }
}

impl std::error::Error for ApprovalsBusy {}

/// Returns the question that asks a person to approve each check command
/// of `commands`, given by its secret's name, its words and its `sign_in`.
/// It warns that a check can print the credential it uses, which mxv
/// discards, so a person does not run one by hand, and that mxv prints the
/// `sign_in` for a person or an agent to run. When `outdated` names a
/// secret whose check had an approval that did not cover the `sign_in`, it
/// first says why it asks again. Its ending at `screen` gives the secret and
/// the command of each check in short, and the number of the checks.
pub(super) fn approval_prompt<'a>(
    screen: Screen,
    outdated: &[&str],
    commands: impl IntoIterator<Item = (&'a str, &'a [String], &'a str)>,
) -> String {
    let mut text = String::new();
    if !outdated.is_empty() {
        text.push_str(&format!(
            "mxv asks again for {}, because an approval now covers the sign_in as well as the check.\n",
            outdated.join(", ")
        ));
    }
    text.push_str("The manifest declares these secrets. mxv runs each check command on this machine, and prints its sign_in when the check fails:\n");
    let mut entries = Vec::new();
    for (name, words, sign_in) in commands {
        entries.push(format!("{name}: {}", ending::brief(&words.join(" "))));
        text.push_str(&format!(
            "  {name}\n    check: [{}]\n    sign_in: {}\n",
            each_in_quotes(words, ", "),
            in_quotes(sign_in)
        ));
    }
    text.push_str(APPROVAL_WARNING);
    text.push_str("mxv prints a sign_in for you or an agent to run. Approve it only if it signs in and prints no secret.\n");
    text.push_str("A yes withdraws any other check or sign_in approved earlier for these secrets in these repositories, such as one another branch declares.\n");
    let last = format!(
        "A yes runs {} outside the sandbox, with everything your account can reach.\nRun these checks now and in any workspace of these repositories that declares the same secret with the same check and sign_in, and print their sign_in when a check fails?",
        crate::archive::counted(entries.len(), "check", "checks")
    );
    let rest = |left| format!("and {left} more, which the list above names");
    text.push_str(&ending::ending(screen, &entries, rest, &last));
    text
}

/// The warning of the approval prompt, which `approval_prompt` prints
/// after the commands.
pub(super) const APPROVAL_WARNING: &str = "A check command can print the credential it uses, such as `op read` does. mxv discards what a check prints, so do not run one by hand.\n";
