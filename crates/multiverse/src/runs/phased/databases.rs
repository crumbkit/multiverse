//! The databases that a workspace's postgres services no longer use, the
//! ones that sort text in another order than their service names, and the
//! MySQL accounts that its mysql services keep locked because they define
//! objects, which `mxv up` names in warnings once it has started the
//! workspace.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::Runs;
use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::phase_plan;
use crate::provision::postgres::{
    collations, database_warnings, existing_databases, in_another_order, order_warnings,
};
use crate::provision::{MysqlSpec, kept_accounts};
use crate::record::Workspace;
use crate::service::ServiceKind;

impl Runs {
    /// Returns the warnings that `mxv up` prints once it has started
    /// `workspace`: those of [`Runs::unused_databases`], then one for each
    /// database that sorts text in another order than the `collation` of its
    /// service gives, then one for each MySQL account that the
    /// workspace's server keeps locked because it defines a view, trigger,
    /// routine or event. The caller holds the workspace's lock.
    #[must_use]
    pub fn service_warnings(&self, workspace: &Workspace, manifest: &Manifest) -> Vec<String> {
        let mut warnings = self.unused_databases(workspace, manifest);
        warnings.extend(self.databases_in_another_order(workspace, manifest));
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
        let Some(cluster) = self.cluster(workspace, manifest) else {
            return Vec::new();
        };
        let existing = existing_databases(&cluster.psql, cluster.port, &cluster.secret, &names);
        database_warnings(former, &existing, &workspace.name)
    }

    /// Returns a warning for each database of `manifest` whose service names
    /// a `collation` and which the running cluster of `workspace` holds with
    /// another order, because PostgreSQL made it before the service named
    /// one. It asks nothing for a manifest that names no collation, and
    /// returns none when the cluster does not answer.
    fn databases_in_another_order(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
    ) -> Vec<String> {
        let collations = collations(manifest);
        if collations.is_empty() {
            return Vec::new();
        }
        let Some(cluster) = self.cluster(workspace, manifest) else {
            return Vec::new();
        };
        let others = in_another_order(&cluster.psql, cluster.port, &cluster.secret, &collations);
        order_warnings(&collations, &others, &cluster.dir)
    }

    /// Returns how to ask the cluster of `workspace`, or `None` for a
    /// workspace without a port for it, without service data or without a
    /// secret.
    fn cluster(&self, workspace: &Workspace, manifest: &Manifest) -> Option<Cluster> {
        let id = workspace.id.as_ref()?;
        let port = *workspace.ports.get(ServiceKind::Postgres.port())?;
        let data = self.service_data(id)?;
        let secret = data.secret().ok().flatten()?;
        Some(Cluster {
            psql: phase_plan::psql(&self.inputs(workspace, id, manifest)),
            port,
            secret,
            dir: data.postgres(),
        })
    }
}

/// How to ask a workspace's PostgreSQL cluster as its superuser.
struct Cluster {
    /// The absolute path of the host's `psql`.
    psql: PathBuf,
    /// The host port of the cluster.
    port: u16,
    /// The secret that the superuser's password derives from.
    secret: ServiceSecret,
    /// The directory of the cluster.
    dir: PathBuf,
}
