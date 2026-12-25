//! The verb `preflight`, and the check that `new`, `restore` and `up` run
//! first, which lists every sign-in that a workspace's manifest needs.
//!
//! The library in [`multiverse`] runs each secret's check command and
//! words the message. This module holds what only a command can do: find
//! the workspace and print the result. No value of a credential reaches
//! it, because the library discards the check's output. The `approval`
//! module asks a person to approve a check command.

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Document, Prose, Run};
use multiverse::{
    Approvals, CHECK_TIMEOUT, HostSource, Outcome, Preflight, Secret, Workspace, in_quotes,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::cli::PreflightArgs;
use crate::environment::Environment;
use crate::failures::shown;
use crate::processes;
use crate::run_failures::RunFailure;

mod approval;

#[cfg(test)]
pub(crate) use approval::ApprovalsBusy;
use approval::approve_first;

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
