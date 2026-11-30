//! The provisioning of a workspace's postgres services: one database for
//! each service, owned by the service's group role, and one login role for
//! each process that needs one, as `crate::service::native::postgres`
//! names them.
//!
//! `mxv-provision` runs the host's `psql` as the superuser over TCP, with
//! the password in its environment and the SQL on its standard input, so
//! no password is on a command line. Each run creates what is missing and
//! sets every login role's password again, so a replaced secret takes
//! effect at the next `up`. It never drops a role or a database. PostgreSQL
//! writes a statement that fails to its own log, so a failed `ALTER ROLE`
//! can put that role's password in the log of `mxv-postgres`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ProvisionError;
use crate::clock;
use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::process::{self, Ran};
use crate::service::native::postgres::{
    SECRET_VARIABLE, SUPERUSER, TASK_ROLE, group, identifier, literal,
};
use crate::service::{HOST, ServiceKind};

#[cfg(test)]
mod tests;

/// How long `psql` may wait to connect.
const CONNECT_SECONDS: &str = "10";

/// The databases and login roles of a workspace's postgres services, and
/// how `mxv-provision` reaches the cluster.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PostgresSpec {
    /// The host port of `mxv-postgres`, or `None` when the workspace holds
    /// none yet.
    pub port: Option<u16>,
    /// The absolute path of the host's `psql`.
    pub psql: PathBuf,
    /// The databases, one for each postgres service, by the service's name.
    pub databases: BTreeSet<String>,
    /// The login roles, each with the databases it may use.
    pub logins: BTreeMap<String, BTreeSet<String>>,
}

impl PostgresSpec {
    /// Returns the spec of the postgres services of `manifest`, with the
    /// port of `ports` and the program `psql`, or `None` when the manifest
    /// has no postgres service. Each process that needs one logs in as its
    /// own name, and every task as [`TASK_ROLE`], which may use every
    /// database.
    pub(crate) fn of(
        manifest: &Manifest,
        ports: &BTreeMap<String, u16>,
        psql: &Path,
    ) -> Option<Self> {
        let databases: BTreeSet<String> = manifest
            .services
            .iter()
            .filter(|(_, service)| service.kind == ServiceKind::Postgres)
            .map(|(name, _)| name.clone())
            .collect();
        if databases.is_empty() {
            return None;
        }
        let mut logins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, process) in &manifest.processes {
            let needed: BTreeSet<String> = manifest
                .needed(process)
                .filter(|(_, service)| service.kind == ServiceKind::Postgres)
                .map(|(service, _)| service.clone())
                .collect();
            if !needed.is_empty() {
                logins.insert(name.clone(), needed);
            }
        }
        logins.insert(TASK_ROLE.to_owned(), databases.clone());
        Some(Self {
            port: ports.get(ServiceKind::Postgres.port()).copied(),
            psql: psql.to_path_buf(),
            databases,
            logins,
        })
    }

    /// Returns the SQL that creates the databases and roles and sets every
    /// login role's password from `secret`, for `psql`'s standard input.
    pub(crate) fn sql(&self, secret: &ServiceSecret) -> String {
        let mut sql = String::from("SET client_min_messages = warning;\n");
        let create = |sql: &mut String, statement: String, exists: String| {
            let _ = writeln!(
                sql,
                "SELECT {} WHERE NOT EXISTS ({exists}) \\gexec",
                literal(&statement)
            );
        };
        for database in &self.databases {
            let (owner, name) = (group(database), identifier(database));
            create(
                &mut sql,
                format!("CREATE ROLE {} NOLOGIN", identifier(&owner)),
                format!("SELECT FROM pg_roles WHERE rolname = {}", literal(&owner)),
            );
            create(
                &mut sql,
                format!("CREATE DATABASE {name} OWNER {}", identifier(&owner)),
                format!(
                    "SELECT FROM pg_database WHERE datname = {}",
                    literal(database)
                ),
            );
            let owner = identifier(&owner);
            let _ = writeln!(sql, "ALTER DATABASE {name} OWNER TO {owner};");
            let _ = writeln!(
                sql,
                "REVOKE CONNECT, TEMPORARY ON DATABASE {name} FROM PUBLIC;"
            );
            let _ = writeln!(
                sql,
                "GRANT CONNECT, TEMPORARY ON DATABASE {name} TO {owner};"
            );
        }
        for (role, databases) in &self.logins {
            let name = identifier(role);
            create(
                &mut sql,
                format!("CREATE ROLE {name} LOGIN"),
                format!("SELECT FROM pg_roles WHERE rolname = {}", literal(role)),
            );
            let password = literal(secret.password(role).reveal());
            let _ = writeln!(sql, "ALTER ROLE {name} WITH LOGIN PASSWORD {password};");
            for database in databases {
                let owner = group(database);
                let _ = writeln!(sql, "GRANT {} TO {name};", identifier(&owner));
                let _ = writeln!(
                    sql,
                    "ALTER ROLE {name} IN DATABASE {} SET role = {};",
                    identifier(database),
                    literal(&owner)
                );
            }
        }
        sql
    }
}

/// Creates the databases and roles of `spec` with `psql`, whose output
/// lands in the log of `mxv-provision`, and logs one line.
///
/// # Errors
///
/// Returns [`ProvisionError::NoBackend`] when the spec has no port,
/// [`ProvisionError::NoSecret`] without a secret, and
/// [`ProvisionError::Postgres`] when `psql` fails or the deadline passes.
pub(crate) fn provision(
    spec: &PostgresSpec,
    secret: Option<&ServiceSecret>,
    deadline: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<(), ProvisionError> {
    let resource = "postgres databases and roles".to_owned();
    let port = spec.port.ok_or_else(|| ProvisionError::NoBackend {
        resource: resource.clone(),
    })?;
    let secret = secret.ok_or(ProvisionError::NoSecret)?;
    let words: Vec<String> = [
        spec.psql.display().to_string().as_str(),
        "-X",
        "-q",
        "-v",
        "ON_ERROR_STOP=1",
        "-f",
        "-",
    ]
    .map(str::to_owned)
    .to_vec();
    let (port, password) = (port.to_string(), secret.password(SUPERUSER));
    let set = [
        ("PGHOST", HOST),
        ("PGPORT", port.as_str()),
        ("PGUSER", SUPERUSER),
        ("PGDATABASE", "postgres"),
        ("PGPASSWORD", password.reveal()),
        ("PGCONNECT_TIMEOUT", CONNECT_SECONDS),
    ];
    let wait = deadline
        .saturating_duration_since(clock::now())
        .max(Duration::from_secs(1));
    let ran = process::run_logged(
        &words,
        &set,
        &[SECRET_VARIABLE],
        spec.sql(secret).into_bytes(),
        wait,
    );
    let failed = match ran {
        Ran::Exited { success: true, .. } => {
            log(&format!(
                "databases {} and their roles exist",
                spec.databases
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            return Ok(());
        }
        Ran::Exited { .. } => "exited with an error, which it wrote above",
        Ran::Unstartable => "could not be started",
        Ran::TimedOut => "did not finish before the deadline",
    };
    Err(ProvisionError::Postgres {
        message: format!("{} {failed}", spec.psql.display()),
    })
}
