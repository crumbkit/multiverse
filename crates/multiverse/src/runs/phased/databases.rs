//! The databases that a workspace's postgres services no longer use, and
//! the MySQL accounts that its mysql services keep locked because they
//! define objects, which `mxv up` names in warnings once it has started the
//! workspace.

use std::collections::BTreeSet;

use super::Runs;
use crate::manifest::Manifest;
use crate::phase_plan;
use crate::provision::{MysqlSpec, database_warnings, existing_databases, kept_accounts};
use crate::record::Workspace;
use crate::service::ServiceKind;

impl Runs {
    /// Returns the warnings that `mxv up` prints once it has started
    /// `workspace`: those of [`Runs::unused_databases`], then one for each
    /// MySQL account that the workspace's server keeps locked because it
    /// defines a view, trigger, routine or event. The caller holds the
    /// workspace's lock.
    #[must_use]
    pub fn service_warnings(&self, workspace: &Workspace, manifest: &Manifest) -> Vec<String> {
        let mut warnings = self.unused_databases(workspace, manifest);
        warnings.extend(self.kept_mysql_accounts(workspace, manifest));
        warnings
    }

    /// Returns a warning for each MySQL account that the running server of
    /// `workspace` keeps locked because it defines objects, as
    /// `provision::mysql::kept` describes. It returns none for a manifest
    /// without a mysql service, a workspace without service data or a
    /// secret, and a server that does not answer.
    fn kept_mysql_accounts(&self, workspace: &Workspace, manifest: &Manifest) -> Vec<String> {
        let has_mysql = manifest
            .services
            .values()
            .any(|service| service.kind == ServiceKind::Mysql);
        let Some(id) = workspace.id.as_ref().filter(|_| has_mysql) else {
            return Vec::new();
        };
        let Some(data) = self.service_data(id) else {
            return Vec::new();
        };
        let Some(secret) = data.secret().ok().flatten() else {
            return Vec::new();
        };
        let client = phase_plan::mysql_client(&self.inputs(workspace, id, manifest));
        MysqlSpec::of(manifest, &client, Some(&data))
            .map(|spec| kept_accounts(&spec, &secret))
            .unwrap_or_default()
    }

    /// Returns a warning for each database of `manifest`'s former
    /// databases that the cluster of `workspace` still holds and no
    /// process uses: a database whose service several checkouts declare,
    /// and a former database that stayed beside its new one. It asks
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
