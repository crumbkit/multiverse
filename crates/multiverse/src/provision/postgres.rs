//! The provisioning of a workspace's postgres services: one database for
//! each service, owned by the service's group role, and one login role for
//! each process that needs one, as `crate::service::native::postgres`
//! names them.
//!
//! `mxv-provision` runs the host's `psql` as the superuser over TCP, with
//! the password in its environment and the SQL on its standard input, so
//! no password is on a command line. Each run creates what is missing and
//! sets every login role's password again, so a replaced secret takes
//! effect at the next `up`. Before it creates anything, it revokes each
//! membership and direct database grant that the needs no longer name,
//! sets NOLOGIN on each process's role that needs no postgres service any
//! more, revokes PUBLIC's access to every database, and ends each session
//! of a role in a database that the needs do not pair it with. It never
//! drops a role or a database. The SQL
//! first sets `log_min_error_statement` to `panic`, so a statement that
//! fails leaves its text, and any password in it, out of the log of
//! `mxv-postgres`, and sets psql's errors to terse, which print no
//! statement text in the log of `mxv-provision`.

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
    GROUP_PREFIX, RESERVED_ROLE_PREFIX, SECRET_VARIABLE, SUPERUSER, TASK_ROLE, group, identifier,
    literal,
};
use crate::service::{HOST, ServiceKind};

#[cfg(test)]
mod tests;

/// How long `psql` may wait to connect.
const CONNECT_SECONDS: &str = "10";

/// How long the provisioning waits for each session it ends to exit.
const TERMINATE_MILLISECONDS: u32 = 5_000;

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
        let mut sql = String::from("SET log_min_error_statement = panic;\n");
        sql.push_str("\\set VERBOSITY terse\n");
        sql.push_str("SET client_min_messages = warning;\n");
        self.revoke_stale(&mut sql);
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

    /// Appends the SQL that takes away every access that [`Self::logins`]
    /// does not pair, before anything is created or granted, so a statement
    /// that fails later cannot leave stale access behind. It revokes each
    /// membership of a group role that the pairs do not name, sets NOLOGIN
    /// on each login role that they do not name, revokes CONNECT and
    /// TEMPORARY from every role that holds them directly on a database it
    /// is not paired with, and from PUBLIC on every database, the
    /// maintenance database `postgres` and the template `template1`
    /// included, and then ends each client session whose role is not
    /// paired with its database. Every role of the cluster other than the
    /// superuser and PostgreSQL's own is one that provisioning made, and
    /// none is dropped, so a process that needs the service again gets its
    /// access back.
    ///
    /// A direct grant is revoked as the database's owner, with CASCADE, so
    /// every grant passed on from it through a grant option goes too. A
    /// role that is still a member of the owner's group acts as the owner,
    /// so PostgreSQL keeps a grant that such a role passed on as itself
    /// until the role loses the need. A process that keeps a need can
    /// equally hand its own password on, so this is no wider than its
    /// access already is.
    fn revoke_stale(&self, sql: &mut String) {
        let pairs = |name: fn(&str) -> String| -> String {
            let pairs: Vec<String> = self
                .logins
                .iter()
                .flat_map(|(role, databases)| {
                    databases.iter().map(move |database| {
                        format!("({}, {})", literal(role), literal(&name(database)))
                    })
                })
                .collect();
            format!("(VALUES {})", pairs.join(", "))
        };
        let (groups, databases) = (pairs(group), pairs(str::to_owned));
        let _ = writeln!(
            sql,
            "SELECT format('REVOKE %I FROM %I', g.rolname, m.rolname) FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, {}) = {} AND (m.rolname, g.rolname) NOT IN {groups} \\gexec",
            GROUP_PREFIX.len(),
            literal(GROUP_PREFIX),
        );
        let logins: Vec<String> = self.logins.keys().map(|role| literal(role)).collect();
        let _ = writeln!(
            sql,
            "SELECT format('ALTER ROLE %I NOLOGIN', rolname) FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, {}) <> {} AND rolname NOT IN ({}) \\gexec",
            RESERVED_ROLE_PREFIX.len(),
            literal(RESERVED_ROLE_PREFIX),
            logins.join(", ")
        );
        let _ = writeln!(
            sql,
            "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles r ON r.oid = a.grantee JOIN pg_roles g ON g.oid = a.grantor WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND NOT r.rolsuper AND r.oid <> d.datdba AND (r.rolname, d.datname) NOT IN {databases} AND (a.grantor = d.datdba OR g.rolsuper) GROUP BY d.datname, r.rolname \\gexec"
        );
        sql.push_str(
            "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname) FROM pg_database \\gexec\n",
        );
        let _ = writeln!(
            sql,
            "SELECT pg_terminate_backend(s.pid, {TERMINATE_MILLISECONDS}) FROM pg_stat_activity s JOIN pg_roles r ON r.oid = s.usesysid WHERE s.backend_type = 'client backend' AND s.pid <> pg_backend_pid() AND NOT r.rolsuper AND (r.rolname, s.datname) NOT IN {databases} \\g /dev/null"
        );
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
