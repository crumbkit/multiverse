//! What `mxv up` and `mxv run` ask a workspace's running database servers.
//! Before they start the services, they ask for a database that an app
//! created again, which the provisioning then repairs. Once `mxv up` has
//! started the workspace, it names in warnings the databases that the
//! postgres services no longer use, the ones that sort text in another order
//! than their service names, and the MySQL accounts that the mysql services
//! keep locked because they define objects. mxv asks only a server that
//! phase saw ready.

use std::collections::BTreeSet;
use std::path::PathBuf;

use phase::ProcessState;

use super::Runs;
use crate::disk::service_data::ServiceSecret;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan;
use crate::provision::postgres::{
    PostgresSpec, collations, database_warnings, existing_databases, in_another_order,
    order_warnings, recreated,
};
use crate::provision::{MysqlSpec, kept_accounts, remove_left_dirs};
use crate::record::Workspace;
use crate::service::{Backend, MYSQL_APP, POSTGRES_APP, PROVISION_APP, ServiceKind};

#[cfg(test)]
mod tests;

impl Runs {
    /// Makes the next start of the services run `mxv-provision` again when
    /// an app dropped the database of its own service in `workspace` and
    /// created it again, as `provision::postgres::repair` describes. It
    /// forgets the oneshot's completion, so when mxv dies after that, the
    /// next `up` or `run` still provisions. `needed` holds the backends that
    /// the caller starts, and it asks nothing without PostgreSQL among them
    /// or without a service that sets `createdb`.
    ///
    /// The caller holds the workspace's lock, so no other command starts the
    /// provisioning meanwhile. One that an ended mxv left running records its
    /// completion by itself, so this asks nothing while it may run, and never
    /// forgets a completion newer than the answer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] when phase cannot read or write its run
    /// record, and [`Error::Busy`] when another command holds its lock. A
    /// server that does not answer is no error.
    pub(super) fn provision_recreated(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        needed: &BTreeSet<Backend>,
    ) -> Result<(), Error> {
        let createdb = manifest.services.values().any(|service| service.createdb);
        let Some(id) = workspace.id.as_ref() else {
            return Ok(());
        };
        if !createdb || !needed.contains(&Backend::Postgres) {
            return Ok(());
        }
        let rows = self.phase_rows(workspace, None)?;
        if rows
            .get(PROVISION_APP)
            .is_some_and(|row| row.state.may_run())
        {
            return Ok(());
        }
        let Some(cluster) = self.cluster(workspace, manifest) else {
            return Ok(());
        };
        let Some(spec) = PostgresSpec::of(manifest, &workspace.ports, &cluster.psql) else {
            return Ok(());
        };
        if recreated(&spec, &cluster.secret).is_empty() {
            return Ok(());
        }
        // mxv's own name is always one that phase accepts.
        let Ok(provision) = phase_plan::app_name(PROVISION_APP) else {
            return Ok(());
        };
        self.phase
            .forget_completion(id, &provision)
            .map(drop)
            .map_err(|error| self.phase_error(id, error))
    }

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
    /// secret, and a server that phase did not see ready or that does not
    /// answer. It first removes the directories that a killed `up` left,
    /// also when the server does not run.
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
        remove_left_dirs(&data.mysql_run());
        if !self.saw_ready(workspace, MYSQL_APP) {
            return Vec::new();
        }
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
    /// another order, because it existed before the service named one or an
    /// app created it again without it. It asks nothing for a manifest that
    /// names no collation, and returns none when the cluster does not answer.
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
        let createdb = manifest
            .services
            .iter()
            .filter(|(_, service)| service.createdb)
            .map(|(name, _)| name.clone())
            .collect();
        order_warnings(&collations, &others, &createdb, &cluster.dir)
    }

    /// Reports whether phase saw the server `app` of `workspace` ready since
    /// its last start, and it still runs.
    fn saw_ready(&self, workspace: &Workspace, app: &str) -> bool {
        self.phase_rows(workspace, None).is_ok_and(|rows| {
            rows.get(app)
                .is_some_and(|row| row.state == ProcessState::Ready)
        })
    }

    /// Returns how to ask the running cluster of `workspace`, for every
    /// question that mxv asks it, or `None` when phase did not see the server
    /// ready and as [`Runs::recorded_cluster`] says.
    fn cluster(&self, workspace: &Workspace, manifest: &Manifest) -> Option<Cluster> {
        if !self.saw_ready(workspace, POSTGRES_APP) {
            return None;
        }
        self.recorded_cluster(workspace, manifest)
    }

    /// Returns the cluster of `workspace`, whether or not it runs, or `None`
    /// for a workspace without a port for it, without service data or without
    /// a secret.
    fn recorded_cluster(&self, workspace: &Workspace, manifest: &Manifest) -> Option<Cluster> {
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
