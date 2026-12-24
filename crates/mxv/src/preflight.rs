//! The verb `preflight`, and the check that `new`, `restore` and `up` run
//! first, which lists every sign-in that a workspace's manifest needs.
//!
//! The library in [`multiverse`] runs each secret's check command and
//! words the message. This module holds what only a command can do: find
//! the workspace and print the result. No value of a credential reaches
//! it, because the library discards the check's output.

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Call, Code, Document, Failure, Field, Prose, Recovery, Run, Then};
use multiverse::{
    Approvals, CHECK_TIMEOUT, HostSource, Outcome, Preflight, Secret, Workspace, each_in_quotes,
    in_quotes,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::cli::PreflightArgs;
use crate::environment::Environment;
use crate::failures::{MxvFailure, WORKSPACE_BUSY, shown};
use crate::processes;
use crate::question::ending::{self, Screen};
use crate::question::seen;
use crate::run_failures::RunFailure;

/// The document that `mxv preflight` prints.
pub(crate) const PREFLIGHT: Document<Prose<PreflightResult>> = Document::new(
    "mxv",
    "preflight",
    3,
    "Each secret that the workspace's manifest declares by its `[secrets.*]` table, whether its check command worked, why when it did not, and the approved `sign_in` of a check that did not work. A table with a source names it and the host, profile or variable it reads, and its check and sign-in are mxv's own.",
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
    /// mxv found the program of its own check of a source table on no
    /// absolute directory of `PATH`.
    NotFound,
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
    /// `unrunnable` when the program does not start, `not_found` when mxv
    /// found the program of a source's check on no absolute directory of
    /// `PATH`, `timed_out` when the command was still running after 20
    /// seconds and mxv stopped it, or `not_approved` when no one approved
    /// the command and mxv did not run it.
    reason: Option<Reason>,
    /// The `sign_in` of the secret's table, which a person approved with
    /// its check, when the check ran and did not work, or null otherwise.
    /// For a table with a source it is mxv's own sign-in, such as `aws sso
    /// login --profile deploy`, and null for a variable.
    sign_in: Option<String>,
    /// The table's source, `github-login`, `aws-profile` or `env`, whose
    /// check is mxv's own, or null for a table with a check and a sign_in.
    source: Option<String>,
    /// The host, the profile or the variable that the source reads, or
    /// null for a table with a check and a sign_in.
    reference: Option<String>,
    /// The folder of the checkout whose own `mxv.toml` names the source
    /// table, or null for the workspace manifest's table and for a table
    /// with a check and a sign_in.
    checkout: Option<String>,
    /// mxv's own check of the source, as a person would type it, or null.
    #[serde(skip)]
    check: Option<String>,
    /// What a person does when the source's program is not installed, or
    /// its variable is not set, or null.
    #[serde(skip)]
    fix: Option<String>,
    /// The manifest file, as a person reads it, that chose a GitHub host
    /// other than github.com, so the person can judge the host before
    /// signing in to it, or null.
    #[serde(skip)]
    chosen_by: Option<String>,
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
                        Outcome::NotFound => Some(Reason::NotFound),
                        Outcome::TimedOut => Some(Reason::TimedOut),
                        Outcome::NotApproved => Some(Reason::NotApproved),
                    },
                    sign_in: checked.sign_in.clone(),
                    source: checked
                        .source
                        .as_ref()
                        .map(|source| source.store().to_owned()),
                    reference: checked
                        .source
                        .as_ref()
                        .map(|source| source.reads().to_owned()),
                    check: checked
                        .source
                        .as_ref()
                        .and_then(HostSource::check)
                        .map(|check| check.words().join(" ")),
                    fix: checked
                        .source
                        .as_ref()
                        .and_then(|source| fix(source, checked.outcome)),
                    checkout: checked.checkout.clone(),
                    chosen_by: checked
                        .chosen_host()
                        .and(checked.file.as_deref())
                        .map(shown),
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
            let name = self.shown_name(secret);
            if let (Some(fix), Some(_)) = (&secret.fix, secret.reason) {
                writeln!(formatter, "{name}: {fix}")?;
                continue;
            }
            match secret.reason {
                None => writeln!(formatter, "{name}: works")?,
                Some(Reason::NotApproved) => writeln!(
                    formatter,
                    "{name}: not checked, because no one approved its command"
                )?,
                Some(reason) => writeln!(
                    formatter,
                    "{name}: sign in with {} (the check {}{}){}",
                    secret.sign_in.as_ref().map_or_else(
                        || format!("the sign_in of `[secrets.{}]`", secret.name),
                        |sign_in| format!("`{sign_in}`"),
                    ),
                    secret
                        .check
                        .as_ref()
                        .map_or_else(String::new, |check| format!("{} ", in_quotes(check))),
                    match reason {
                        Reason::Unrunnable | Reason::NotFound => "could not start",
                        Reason::TimedOut => "did not finish in time",
                        Reason::Failed | Reason::NotApproved => "failed",
                    },
                    secret
                        .chosen_by
                        .as_ref()
                        .map_or_else(String::new, |file| format!(
                            "; {file} chose this host, so sign in only if you know it",
                            file = in_quotes(&file)
                        )),
                )?,
            }
        }
        match &self.message {
            Some(message) => writeln!(formatter, "{message}."),
            None => writeln!(formatter, "Every sign-in works."),
        }
    }
}

impl PreflightResult {
    /// Returns the name of `secret` as its line shows it: with the file
    /// that names its table when another row has the same name, as two
    /// checkouts that give one name different sources do.
    fn shown_name(&self, secret: &SecretRow) -> String {
        let shared = self
            .secrets
            .iter()
            .filter(|other| other.name == secret.name)
            .count()
            > 1;
        match (&secret.checkout, shared) {
            (_, false) => secret.name.clone(),
            (Some(folder), true) => format!(
                "{} (the checkout {folder})",
                secret.name,
                folder = in_quotes(&folder)
            ),
            (None, true) => format!("{} (the workspace manifest)", secret.name),
        }
    }
}

/// Returns what a person does about the source `source` whose check
/// showed `outcome`, when it is no sign-in: install its program, or set
/// its variable. It is `None` for a check that worked or that a sign-in
/// fixes.
fn fix(source: &HostSource, outcome: Outcome) -> Option<String> {
    match (source, outcome) {
        (_, Outcome::Works | Outcome::NotApproved) => None,
        (HostSource::Env { variable }, _) => Some(format!(
            "set {variable} in the environment you run mxv in (it is not set)"
        )),
        (_, Outcome::NotFound) => source.program().map(|(program, tool)| {
            format!("install {tool}, `{program}`, which mxv did not find on PATH")
        }),
        _ => None,
    }
}

/// Runs the checks of `secrets` that a person approved for `workspace`,
/// and mxv's own check of each of `sources`, and returns what they showed.
fn check(
    environment: &Environment,
    workspace: &Workspace,
    secrets: &[Checkable],
    sources: &[(String, HostSource, PathBuf)],
) -> Preflight {
    Preflight::run(secrets, &approvals(environment, workspace), CHECK_TIMEOUT).with_sources(
        sources,
        &workspace.path,
        environment.caller(),
        CHECK_TIMEOUT,
    )
}

/// A secret with its name and the directory its check runs in.
type Checkable = (String, Secret, PathBuf);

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
/// print the `sign_in`s, and records a yes. Without a terminal, with
/// `--no-input`, or when a coding agent runs mxv, it asks nothing and
/// approves nothing. Each command prints as a list of its quoted words and
/// each `sign_in` as a quoted string, so escape characters and the
/// boundaries between words show.
fn approve_first(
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
fn ask_and_approve(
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
fn approval_failure(error: multiverse::Error, workspace: &str) -> crumbkit::Error {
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
fn approval_prompt<'a>(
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
const APPROVAL_WARNING: &str = "A check command can print the credential it uses, such as `op read` does. mxv discards what a check prints, so do not run one by hand.\n";

/// Checks the secrets of the workspace that `args` names, or of the one
/// that holds the current directory. When a person can answer and
/// `--no-input` is not set, it first asks the person to approve each check
/// command that no approval covers.
pub(crate) fn preflight(
    output: &mut Run,
    environment: &Environment,
    args: &PreflightArgs,
) -> Result<Prose<PreflightResult>, crumbkit::Error> {
    let context = processes::context(environment, args.workspace.as_ref(), &[])?;
    let secrets = context.workspace.secrets().map_err(|error| {
        crumbkit::Error::from(RunFailure::manifest_of(&context.workspace)(error))
    })?;
    let sources = context.workspace.secret_sources().map_err(|error| {
        crumbkit::Error::from(RunFailure::manifest_of(&context.workspace)(error))
    })?;
    approve_first(output, environment, &context.workspace, &secrets)?;
    let report = check(environment, &context.workspace, &secrets, &sources);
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
        && let Ok(sources) = workspace.secret_sources()
        && let Some(message) = check(environment, workspace, &secrets, &sources).message()
    {
        crate::warn(&[message]);
    }
}

#[cfg(test)]
mod tests;
