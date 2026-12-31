//! The batch that `up` and `restart` print: a row for each unit that
//! started or did not, then a failure for each unit left out because one
//! of its secrets could not be read. A failure quotes the `sign_in` of the
//! `[secrets.*]` table named after the variable only when a person
//! approved that `sign_in` with the table's current check.

use crumbkit::{Batch, Row};
use multiverse::{ProcessNote, ProcessStatus, SecretFailure, SecretProblem};

use super::Context;
use crate::run_failures::secrets::Withheld;
use crate::run_failures::{RunFailure, TaskCall};

/// The command that starts units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Starter {
    /// `mxv up`.
    Up,
    /// `mxv restart`.
    Restart,
    /// `mxv run`, which starts the services of its task.
    Run,
}

impl Starter {
    /// Returns the words of the command whose document the rows belong to. A
    /// run prints no rows.
    pub(super) const fn command(self) -> &'static [&'static str] {
        match self {
            Self::Up | Self::Run => &["up"],
            Self::Restart => &["restart"],
        }
    }

    /// Takes out of `notes` those that this command does not show: only
    /// `mxv up` shows an outdated extension here. `mxv run` says it itself,
    /// before the start, and `mxv restart` does not say it.
    pub(super) fn keep_own(self, notes: &mut Vec<ProcessNote>) {
        if self != Self::Up {
            notes.retain(|note| !matches!(note, ProcessNote::ExtensionOutdated { .. }));
        }
    }

    /// Does what [`Starter::keep_own`] does to the notes of each of
    /// `statuses`.
    pub(super) fn keep_own_of(self, statuses: &mut [ProcessStatus]) {
        for status in statuses {
            self.keep_own(&mut status.notes);
        }
    }
}

/// Reports whether `status` is of a unit that did not start because a unit
/// it depends on lacks a secret.
pub(super) fn not_started(status: &ProcessStatus) -> bool {
    status
        .notes
        .iter()
        .any(|note| matches!(note, ProcessNote::NotStarted { .. }))
}

/// Returns the batch of the command `command` in the workspace of
/// `context`: the `row` of each of `statuses`, in order, then a failure for
/// each unit of `withheld`, keyed by the units' names.
pub(super) fn started<R: Row>(
    command: &'static [&'static str],
    context: &Context,
    statuses: &[ProcessStatus],
    withheld: Vec<SecretFailure>,
    row: impl Fn(&ProcessStatus) -> R,
) -> Batch<R, RunFailure> {
    let keys: Vec<&str> = statuses
        .iter()
        .map(|status| status.name.as_str())
        .chain(withheld.iter().map(|failure| failure.consumer.entry()))
        .collect();
    let mut batch = Batch::new(command, "processes", &keys);
    batch.extend(statuses.iter().map(|status| Ok(row(status))));
    let running = if withheld.is_empty() {
        Vec::new()
    } else {
        let running = context.runs.running(&context.workspace);
        running.unwrap_or_default()
    };
    batch.extend(withheld.into_iter().map(|failure| {
        let still_runs = running.iter().any(|unit| failure.consumer.is_unit(unit));
        Err(secret_failure(context, failure, still_runs))
    }));
    batch
}

/// Returns the failure of a unit that the command of `context` left out for the
/// reason `failure`. `still_runs` says that an earlier command started the
/// unit and it keeps running.
pub(super) fn secret_failure(
    context: &Context,
    failure: SecretFailure,
    still_runs: bool,
) -> RunFailure {
    withheld(context, failure, still_runs, None)
}

/// Returns the failure of the task `task` that the command of `context` did not
/// run for the reason `failure`.
pub(crate) fn task_secret_failure(
    context: &Context,
    failure: SecretFailure,
    task: TaskCall,
) -> RunFailure {
    withheld(context, failure, false, Some(task))
}

/// Returns the failure of the unit, or of `task` when it is given, as
/// [`secret_failure`] and [`task_secret_failure`] do.
fn withheld(
    context: &Context,
    failure: SecretFailure,
    still_runs: bool,
    task: Option<TaskCall>,
) -> RunFailure {
    let sign_in = approved_sign_in(context, &failure);
    RunFailure::Secret {
        workspace: context.workspace.name.to_string(),
        failure: Box::new(Withheld {
            failure,
            sign_in,
            still_runs,
            restart: context.restart,
            now: context.now,
            task,
        }),
    }
}

/// Returns the `sign_in` of the `[secrets.*]` table named after the
/// variable of `failure` when its store could not give the value and the
/// workspace's approvals cover the table's current check and `sign_in`, or
/// `None`. A manifest that cannot be read gives `None`, so the recovery
/// keeps the words that name only the table.
fn approved_sign_in(context: &Context, failure: &SecretFailure) -> Option<String> {
    if matches!(
        failure.problem,
        SecretProblem::NotGranted | SecretProblem::SetInManifest | SecretProblem::Changed
    ) {
        return None;
    }
    let table = failure.sign_in_table.as_ref()?;
    let secrets = context.workspace.secrets().ok()?;
    let (name, secret, _) = secrets.into_iter().find(|(name, _, _)| name == table)?;
    context
        .approvals
        .covers(&name, &secret)
        .then_some(secret.sign_in)
}
