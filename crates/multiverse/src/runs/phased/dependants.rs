//! The running units that depend on a unit, which `mxv down` must stop with
//! it: it keeps a named unit that a running unit outside the stopped set
//! needs.

use std::collections::{BTreeMap, BTreeSet};

use phase::{AppName, StatusRow, WorkspaceId};

use super::app;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::Runs;

impl Runs {
    /// Returns, for each app of the run record of the workspace whose stable
    /// id is `id`, the apps that may run, as phase's status rows `rows` say,
    /// and that depend on it, directly or through other apps, in name order.
    ///
    /// # Errors
    ///
    /// Returns the failure of phase to read the record.
    pub(super) fn needed_by_running(
        &self,
        id: &WorkspaceId,
        rows: &BTreeMap<String, StatusRow>,
    ) -> Result<BTreeMap<AppName, Vec<AppName>>, Error> {
        let running: BTreeSet<AppName> = rows
            .iter()
            .filter(|(_, row)| row.state.may_run())
            .filter_map(|(name, _)| app(name))
            .collect();
        self.phase
            .needed_by(id, &running)
            .map_err(|error| self.phase_error(id, error))
    }

    /// Returns the units of `workspace` that a `mxv down` of `unit` has to
    /// name too, in the order in which its refusal names them: those that may
    /// run and depend on `unit`. The answer goes into the text of a failure,
    /// so a record that cannot be read names none.
    pub(super) fn dependants(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        unit: &str,
    ) -> Vec<String> {
        let needed = self
            .phase_rows(workspace, Some(manifest))
            .and_then(|rows| self.needed_by_running(id, &rows))
            .unwrap_or_default();
        app(unit)
            .and_then(|app| needed.get(&app))
            .into_iter()
            .flatten()
            .map(|dependant| dependant.as_str().to_owned())
            .collect()
    }
}
