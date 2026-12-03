//! The verb `preflight`, and the check that `new`, `restore` and `up` run
//! first, which lists every sign-in that a workspace's manifest needs.
//!
//! The library in [`multiverse`] runs each secret's check command and
//! words the message. This module holds what only a command can do: find
//! the workspace and print the result. No value of a credential reaches
//! it, because the library discards the check's output.

use std::fmt;

use crumbkit::{Document, Prose};
use multiverse::{Approvals, CHECK_TIMEOUT, Outcome, Preflight, Secret, Workspace};
use schemars::JsonSchema;
use serde::Serialize;

use crate::cli::PreflightArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::run_failures::RunFailure;

/// The document that `mxv preflight` prints.
pub(crate) const PREFLIGHT: Document<Prose<PreflightResult>> = Document::new(
    "mxv",
    "preflight",
    3,
    "Each secret that the workspace's manifest declares by its `[secrets.*]` table, whether its check command worked, why when it did not, and the approved `sign_in` of a check that did not work.",
);

/// Whether the workspace can start work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PreflightState {
    /// Every check worked, or the manifest declares no secret.
    Ready,
    /// At least one check did not work or did not run, and the person has
    /// to sign in or approve it.
    SignInNeeded,
}

/// Why a check did not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    /// The command exited with another code or a signal.
    Failed,
    /// The program does not start.
    Unrunnable,
    /// The command was still running at the timeout.
    TimedOut,
    /// No one approved the command line.
    NotApproved,
}

/// One secret and what its check showed.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct SecretRow {
    /// The secret's name in the manifest.
    name: String,
    /// Whether the check command exited with 0.
    works: bool,
    /// Why the check did not work, or null when it did: `failed`,
    /// `unrunnable` when the program does not start, `timed_out` when the
    /// command was still running after 20 seconds and mxv stopped it, or
    /// `not_approved` when no one approved the command and mxv did not run
    /// it.
    reason: Option<Reason>,
    /// The `sign_in` of the secret's table, which a person approved with
    /// its check, when the check ran and did not work, or null otherwise.
    sign_in: Option<String>,
}

/// What `mxv preflight` found.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PreflightResult {
    /// The workspace's name.
    workspace: String,
    /// Whether the workspace can start work.
    state: PreflightState,
    /// Each secret, in name order.
    secrets: Vec<SecretRow>,
    /// One message that quotes the approved `sign_in` of every check that
    /// did not work, with its `[secrets.*]` table, and names every check
    /// that no one approved, or null when none is needed. It never quotes
    /// the `sign_in` of a check that no one approved.
    message: Option<String>,
}

impl From<(&str, &Preflight)> for PreflightResult {
    fn from((workspace, report): (&str, &Preflight)) -> Self {
        let message = report.message();
        Self {
            workspace: workspace.to_owned(),
            state: if message.is_some() {
                PreflightState::SignInNeeded
            } else {
                PreflightState::Ready
            },
            secrets: report
                .checked
                .iter()
                .map(|checked| SecretRow {
                    name: checked.name.clone(),
                    works: checked.outcome == Outcome::Works,
                    reason: match checked.outcome {
                        Outcome::Works => None,
                        Outcome::Failed => Some(Reason::Failed),
                        Outcome::Unrunnable => Some(Reason::Unrunnable),
                        Outcome::TimedOut => Some(Reason::TimedOut),
                        Outcome::NotApproved => Some(Reason::NotApproved),
                    },
                    sign_in: checked.sign_in.clone(),
                })
                .collect(),
            message,
        }
    }
}

impl fmt::Display for PreflightResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.secrets.is_empty() {
            return writeln!(
                formatter,
                "The manifest of {} declares no secret, so no sign-in is needed.",
                self.workspace
            );
        }
        for secret in &self.secrets {
            match secret.reason {
                None => writeln!(formatter, "{}: works", secret.name)?,
                Some(Reason::NotApproved) => writeln!(
                    formatter,
                    "{}: not checked, because no one approved its command",
                    secret.name
                )?,
                Some(reason) => writeln!(
                    formatter,
                    "{}: sign in with {} (the check {})",
                    secret.name,
                    secret.sign_in.as_ref().map_or_else(
                        || format!("the sign_in of `[secrets.{}]`", secret.name),
                        |sign_in| format!("`{sign_in}`"),
                    ),
                    match reason {
                        Reason::Unrunnable => "could not start",
                        Reason::TimedOut => "did not finish in time",
                        Reason::Failed | Reason::NotApproved => "failed",
                    }
                )?,
            }
        }
        match &self.message {
            Some(message) => writeln!(formatter, "{message}."),
            None => writeln!(formatter, "Every sign-in works."),
        }
    }
}

/// Runs the checks of `secrets` that a person approved for `workspace`
/// and returns what they showed.
fn check(environment: &Environment, workspace: &Workspace, secrets: &[Checkable]) -> Preflight {
    Preflight::run(secrets, &approvals(environment, workspace), CHECK_TIMEOUT)
}

/// A secret with its name and the directory its check runs in.
type Checkable = (String, Secret, std::path::PathBuf);

/// Returns the approvals that mxv's state directory holds for the
/// repositories of `workspace`. Without a state directory nothing is
/// approved.
pub(crate) fn approvals(environment: &Environment, workspace: &Workspace) -> Approvals {
    environment.state().map_or_else(
        |_| Approvals::none(),
        |state| Approvals::in_state(&state, &workspace.approval_scope()),
    )
}

/// Lists the check commands and `sign_in`s that no approval covers and
/// asks the person at the terminal whether mxv may run the checks and
/// print the `sign_in`s, and records a yes. Without a terminal, or with
/// `--no-input`, it asks nothing and approves nothing. Each command prints
/// as a list of its quoted words and each `sign_in` as a quoted string, so
/// escape characters and the boundaries between words show.
fn approve_first(
    environment: &Environment,
    workspace: &Workspace,
    secrets: &[Checkable],
    no_input: bool,
) -> Result<(), crumbkit::Error> {
    if no_input || !crate::person_can_answer() {
        return Ok(());
    }
    let approvals = Approvals::in_state(&environment.state()?, &workspace.approval_scope());
    let new: Vec<&Checkable> = secrets
        .iter()
        .filter(|(_, secret, _)| !approvals.covers(secret))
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
        &outdated,
        new.iter().map(|(name, secret, _)| {
            (name.as_str(), secret.check.words(), secret.sign_in.as_str())
        }),
    );
    if processes::answer(
        &text,
        &mut crate::stderr_writer(),
        &mut crate::stdin_reader(),
    ) {
        // Every secret, so a yes keeps the approved sign_in of each other
        // secret that shares a check with a new one.
        let secrets: Vec<&Secret> = secrets.iter().map(|(_, secret, _)| secret).collect();
        approvals.approve(&secrets).map_err(MxvFailure::from)?;
    }
    Ok(())
}

/// Returns the question that asks a person to approve each check command
/// of `commands`, given by its secret's name, its words and its `sign_in`.
/// It warns that a check can print the credential it uses, which mxv
/// discards, so a person does not run one by hand, and that mxv prints the
/// `sign_in` for a person or an agent to run. When `outdated` names a
/// secret whose check had an approval that did not cover the `sign_in`, it
/// first says why it asks again.
fn approval_prompt<'a>(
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
    for (name, words, sign_in) in commands {
        text.push_str(&format!(
            "  {name}\n    check: {words:?}\n    sign_in: {sign_in:?}\n"
        ));
    }
    text.push_str(APPROVAL_WARNING);
    text.push_str("mxv prints a sign_in for you or an agent to run. Approve it only if it signs in and prints no secret.\n");
    text.push_str("Run these checks now and in any workspace of these repositories that declares the same commands, and print their sign_in when a check fails? [y/N] ");
    text
}

/// The warning of the approval prompt, which `approval_prompt` prints
/// after the commands.
const APPROVAL_WARNING: &str = "A check command can print the credential it uses, such as `op read` does. mxv discards what a check prints, so do not run one by hand.\n";

/// Checks the secrets of the workspace that `args` names, or of the one
/// that holds the current directory. At a terminal, unless `--no-input` is set, it first asks the person
/// to approve each check command that no approval covers.
pub(crate) fn preflight(
    environment: &Environment,
    args: &PreflightArgs,
    no_input: bool,
) -> Result<Prose<PreflightResult>, crumbkit::Error> {
    let context = processes::context(environment, args.workspace.as_ref(), &[])?;
    let secrets = context
        .workspace
        .secrets()
        .map_err(|error| crumbkit::Error::from(RunFailure::Manifest(error)))?;
    approve_first(environment, &context.workspace, &secrets, no_input)?;
    let report = check(environment, &context.workspace, &secrets);
    Ok(Prose::new(PreflightResult::from((
        context.workspace.name.as_str(),
        &report,
    ))))
}

/// Prints one warning on standard error that quotes the approved `sign_in`
/// of every check that did not work and names every check that no one
/// approved, or nothing when
/// its checks all work. A manifest that cannot be read or declares no
/// secret prints nothing, because the verbs that call this report their
/// own manifest failures.
pub(crate) fn announce(environment: &Environment, workspace: &Workspace) {
    if let Ok(secrets) = workspace.secrets()
        && let Some(message) = check(environment, workspace, &secrets).message()
    {
        crate::warn(&[message]);
    }
}

#[cfg(test)]
mod tests {
    use super::{APPROVAL_WARNING, approval_prompt};

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn the_approval_prompt_warns_that_a_check_prints_its_credential_and_must_not_be_run_by_hand() {
        let words = words("op read op://acme-vault/acme-item/credential");

        let prompt = approval_prompt(&[], [("acme", words.as_slice(), "op signin")]);

        assert!(prompt.contains(APPROVAL_WARNING), "{prompt}");
        assert!(prompt.contains("do not run one by hand"), "{prompt}");
        let warning = prompt.find(APPROVAL_WARNING).unwrap();
        let question = prompt.find("[y/N]").unwrap();
        assert!(warning < question, "{prompt}");
    }

    #[test]
    fn the_approval_prompt_shows_each_check_and_its_sign_in_before_the_question() {
        let words = words("aws sts get-caller-identity --profile work");

        let prompt = approval_prompt(
            &[],
            [("aws", words.as_slice(), "aws sso login --profile work")],
        );

        assert_eq!(
            prompt,
            concat!(
                "The manifest declares these secrets. mxv runs each check command on this machine, and prints its sign_in when the check fails:\n",
                "  aws\n",
                "    check: [\"aws\", \"sts\", \"get-caller-identity\", \"--profile\", \"work\"]\n",
                "    sign_in: \"aws sso login --profile work\"\n",
                "A check command can print the credential it uses, such as `op read` does. mxv discards what a check prints, so do not run one by hand.\n",
                "mxv prints a sign_in for you or an agent to run. Approve it only if it signs in and prints no secret.\n",
                "Run these checks now and in any workspace of these repositories that declares the same commands, and print their sign_in when a check fails? [y/N] ",
            )
        );
    }

    #[test]
    fn the_approval_prompt_says_first_why_it_asks_again_for_a_check_with_an_old_approval() {
        let words = words("true");

        let prompt = approval_prompt(&["aws"], [("aws", words.as_slice(), "aws sso login")]);

        assert!(
            prompt.starts_with(
                "mxv asks again for aws, because an approval now covers the sign_in as well as the check.\nThe manifest declares these secrets."
            ),
            "{prompt}"
        );
    }

    #[test]
    fn the_approval_prompt_gives_no_reason_when_no_check_had_an_old_approval() {
        let words = words("true");

        let prompt = approval_prompt(&[], [("aws", words.as_slice(), "aws sso login")]);

        assert!(prompt.starts_with("The manifest declares"), "{prompt}");
        assert!(!prompt.contains("asks again"), "{prompt}");
    }
}
