//! The rollback of a failed or cancelled `up`, which stops the apps that it
//! started from nothing and warns of each one that it could not stop.

use phase::{AppOutcome, Report, Selection, Target, WorkspaceId};

use super::started_from_nothing;
use crate::clock;
use crate::name::WorkspaceName;
use crate::printable::printable;
use crate::runs::{ProcessNote, Runs};

impl Runs {
    /// Stops the apps that a failed `up` started from nothing, as its
    /// `report` names them, and returns a warning for each one that phase
    /// did not stop. An app that `up` restarted ran before it, so that app
    /// keeps running. The caller reports the failure that stopped `up`, and
    /// `mxv down` stops what the warnings name.
    pub(super) fn roll_back_phase(
        &self,
        workspace: &WorkspaceName,
        id: &WorkspaceId,
        report: &Report,
    ) -> Vec<ProcessNote> {
        let started = started_from_nothing(report);
        if started.is_empty() {
            return Vec::new();
        }
        let deadline = clock::now() + self.stop_wait(started.len());
        let down = self
            .phase
            .down(id, &Selection::only(started.clone()), deadline)
            .map_err(|error| error.to_string());
        unstopped(workspace, &started, down)
    }
}

/// Returns a warning for each app of `started`, of the workspace
/// `workspace`, that `down` did not stop: every one when `down` holds the
/// reason that phase could not stop them, and otherwise each one whose
/// outcome says that it may still run.
pub(super) fn unstopped(
    workspace: &WorkspaceName,
    started: &[Target],
    down: Result<Report, String>,
) -> Vec<ProcessNote> {
    started
        .iter()
        .filter_map(|target| {
            let reason = match &down {
                Err(reason) => reason.clone(),
                Ok(report) => left_running(report, target)?,
            };
            let unit = target.app.as_str();
            Some(ProcessNote::NotStopped {
                unit: unit.to_owned(),
                message: format!(
                    "mxv up started {unit} and could not stop it after the failure: {}; \
                     `mxv down -w {workspace} {unit}` stops it",
                    printable(&reason)
                ),
            })
        })
        .collect()
}

/// Returns why the app of `target` may still run after the stop that
/// `report` describes, or `None` when phase stopped it or found it stopped.
fn left_running(report: &Report, target: &Target) -> Option<String> {
    let outcome = report
        .apps
        .iter()
        .find(|app| app.app == target.app)
        .map(|app| &app.outcome);
    let reason = match outcome {
        Some(AppOutcome::Stopped | AppOutcome::NotRunning) => return None,
        Some(AppOutcome::StopUncertain) => "the deadline passed while phase was stopping it",
        Some(AppOutcome::Left) => "phase left processes of it that it could not stop",
        Some(AppOutcome::KeptRunning { .. }) => "other running apps need it",
        Some(AppOutcome::Errored { message, .. }) => message,
        _ => "phase did not report that it stopped",
    };
    Some(reason.to_owned())
}
