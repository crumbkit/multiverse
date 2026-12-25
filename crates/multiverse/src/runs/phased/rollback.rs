//! The rollback of a failed or cancelled `up`, which stops the apps that it
//! started from nothing and warns of each one that it could not stop.

use phase::{AppOutcome, Report, Selection, Target, WorkspaceId};

use crate::clock;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::printable::printable;
use crate::record::Workspace;
use crate::runs::{ProcessNote, Runs};

/// Returns the apps of `report` that a failed `up` rolls back.
pub(super) fn started_from_nothing(report: &Report) -> Vec<Target> {
    report
        .apps
        .iter()
        .filter(|app| matches!(app.outcome, AppOutcome::Started))
        .map(|app| Target {
            app: app.app.clone(),
            process: None,
        })
        .collect()
}

impl Runs {
    /// Stops the apps that a failed `up` started from nothing, as its
    /// `report` names them, and returns a warning for each one that phase
    /// did not stop. An app that `up` restarted ran before it, so that app
    /// keeps running. The caller reports the failure that stopped `up`, and
    /// `mxv down` stops what the warnings name.
    pub(super) fn roll_back_phase(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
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
        unstopped(&workspace.name, &started, down, |unit| {
            self.dependants(workspace, manifest, id, unit)
        })
    }
}

/// Returns a warning for each app of `started`, of the workspace
/// `workspace`, that `down` did not stop: every one when `down` holds the
/// reason that phase could not stop them, and otherwise each one whose
/// outcome says that it may still run. `dependants` gives the running units
/// that depend on a unit, which the `mxv down` of the warning names too,
/// because it keeps a unit that a running one needs.
pub(super) fn unstopped(
    workspace: &WorkspaceName,
    started: &[Target],
    down: Result<Report, String>,
    dependants: impl Fn(&str) -> Vec<String>,
) -> Vec<ProcessNote> {
    started
        .iter()
        .filter_map(|target| {
            let reason = match &down {
                Err(reason) => reason.clone(),
                Ok(report) => left_running(report, target)?,
            };
            let unit = target.app.as_str();
            let by = dependants(unit);
            let (named, stops) = if by.is_empty() {
                (unit.to_owned(), "stops it".to_owned())
            } else {
                (
                    format!("{} {unit}", by.join(" ")),
                    format!(
                        "stops it and the running units that depend on it: {}",
                        by.join(", ")
                    ),
                )
            };
            Some(ProcessNote::NotStopped {
                unit: unit.to_owned(),
                message: format!(
                    "mxv started {unit} and could not stop it after the failure: {}; \
                     `mxv down -w {workspace} {named}` {stops}",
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
