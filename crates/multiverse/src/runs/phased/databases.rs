//! The databases that a workspace's postgres services no longer use, which
//! `mxv up` names in a warning once it has started the workspace.

use std::collections::BTreeSet;

use super::Runs;
use crate::manifest::Manifest;
use crate::phase_plan;
use crate::provision::{database_warnings, existing_databases};
use crate::record::Workspace;
use crate::service::ServiceKind;

impl Runs {
    /// Returns a warning for each database of `manifest`'s former
    /// databases that the cluster of `workspace` still holds and no
    /// process uses: a database that several checkouts shared under one
    /// name, and a former database that stayed beside its new one. It asks
    /// the running cluster, so it returns none for a workspace without a
    /// former database, without a cluster, or whose cluster does not
    /// answer.
    #[must_use]
    pub fn unused_databases(&self, workspace: &Workspace, manifest: &Manifest) -> Vec<String> {
        let former = &manifest.former_databases;
        let names: BTreeSet<String> = former
            .shared
            .keys()
            .chain(former.renamed.values())
            .cloned()
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let (Some(id), Some(port)) = (
            workspace.id.as_ref(),
            workspace.ports.get(ServiceKind::Postgres.port()),
        ) else {
            return Vec::new();
        };
        let Some(secret) = self
            .service_data(id)
            .and_then(|data| data.secret().ok().flatten())
        else {
            return Vec::new();
        };
        let psql = phase_plan::psql(&self.inputs(workspace, id, manifest));
        let existing = existing_databases(&psql, *port, &secret, &names);
        database_warnings(former, &existing, &workspace.name)
    }
}
