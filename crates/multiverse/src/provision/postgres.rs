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
//! every grant that a role other than a database's owner made, every grant
//! option, and PUBLIC's access to every database, sets NOLOGIN on each
//! process's role that needs no postgres service any more, and ends every
//! session of a role that lost any of these, of a role in a database that
//! the needs do not pair it with, that holds or waits for a lock of a row
//! of the role or database catalogs, or that is still starting, as
//! `PostgresSpec::revoke_stale` orders it. A database it creates refuses
//! connections until PUBLIC has lost its CONNECT. Each run gives
//! CREATEDB to the owner role of each service that sets `createdb` and
//! takes it from every other owner role. It also lets each login role that
//! needs such a service, and no other, connect to the database `postgres`,
//! as the `maintenance` module describes. Such a login can drop its
//! service's own database and create it again, which the `repair` module
//! finds and repairs. The provisioning never drops a role or a database.
//! Before it creates any database, it renames each database that a
//! checkout's postgres service had under its former name, as the `rename`
//! module describes. It creates a database whose service names a
//! collation with that order of text, as the `collation` module describes,
//! and it creates the extensions that a service names last, as the
//! `extensions` module describes. The SQL
//! first sets `log_min_error_statement` to `panic`, so a statement that
//! fails leaves its text, and any password in it, out of the log of
//! `mxv-postgres`, sets psql's errors to terse, which print no statement
//! text in the log of `mxv-provision`, and resolves names only in
//! `pg_catalog`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};

use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::service::native::postgres::{TASK_ROLE, group, identifier, literal};
use crate::service::{Collation, Extension, ServiceKind};

mod collation;
mod extensions;
mod maintenance;
mod rename;
mod repair;
mod revoke;
mod run;
#[cfg(test)]
mod tests;

pub(crate) use collation::{collations, in_another_order, order_warnings};
pub(crate) use rename::{existing_databases, warnings as database_warnings};
pub(crate) use repair::recreated;
pub(crate) use run::provision;

/// The limits of the provisioning's session: a statement that runs or
/// waits for a lock too long, or writes too much to temporary files,
/// fails in the server, so the run fails and rolls back.
const LIMITS: &str =
    "SET statement_timeout = '30s';\nSET lock_timeout = '5s';\nSET temp_file_limit = '64MB';\n";

/// The search path of the provisioning's session: PostgreSQL's own schema,
/// so no function, operator or type that a role created in `public` takes
/// the place of a built-in one, which PostgreSQL would otherwise pick when
/// its argument types fit better.
const SEARCH_PATH: &str = "SET search_path = pg_catalog, pg_temp;\n";

/// How many times a step that takes the locks of the rows it changes ends
/// the sessions that hold them and tries again, and how long each try
/// waits for a lock.
const LOCK_TRIES: u32 = 20;
const LOCK_WAIT: &str = "500ms";

/// The condition of an internal error other than the one PostgreSQL
/// raises when a row that a statement waited for was changed or deleted by
/// a session that then committed. A try of the locking step, or of the
/// step that sets up each database's owner and access, ends with that
/// error and runs again, and with any other the run fails.
///
/// PostgreSQL gives that error the same SQLSTATE as every other internal
/// error, so this tells them apart by its English message text. That works
/// only while the server writes its messages in English. It does because
/// `crate::service::native::postgres` runs `initdb` with `--no-locale`, so
/// the cluster's `lc_messages` is `C`, and because `mxv-provision` runs
/// with only the variables of the phase plan, which name no `PGOPTIONS`,
/// so nothing sets another `lc_messages` for the provisioning's session.
/// The ICU locale of a database with a collation sets no `lc_messages`.
/// A change that lets the server translate its messages makes such a
/// commit fail the run in place of retrying it, so that change must also
/// check `lc_messages` at the start of the run or tell the errors apart
/// another way.
const NOT_CONCURRENT: &str = "(SQLSTATE = 'XX000' AND SQLERRM NOT IN ('tuple concurrently updated', 'tuple concurrently deleted'))";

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
    /// The databases that move from a former name, each by its new name
    /// with its former name, as [`crate::manifest::FormerDatabases`] names
    /// them. No former name is a database of [`Self::databases`].
    #[serde(default)]
    pub renamed: BTreeMap<String, String>,
    /// The databases whose owner role may create databases, one for each
    /// postgres service that sets `createdb`. Every other owner role of
    /// [`Self::databases`] may not. It is left out of the argument of
    /// `mxv-provision` when empty, so a workspace that sets no `createdb`
    /// keeps the plan it had.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub createdb: BTreeSet<String>,
    /// The login roles that may connect to the database `postgres`, each
    /// with the database whose owner role it takes there: the first by name
    /// of the ones it may use in [`Self::createdb`]. It is part of the
    /// argument of `mxv-provision`, so a workspace that an mxv without it
    /// provisioned is provisioned again at the next `up`. It is left out
    /// when empty, so a workspace that sets no `createdb` keeps the plan it
    /// had.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub maintenance: BTreeMap<String, String>,
    /// The extensions of each database whose postgres service names one. It
    /// is left out of the argument of `mxv-provision` when empty, so a
    /// workspace that names no extension keeps the plan it had.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, BTreeSet<Extension>>,
    /// The collation of each database whose postgres service names one. It
    /// is left out of the argument of `mxv-provision` when empty, so a
    /// workspace that names no collation keeps the plan it had.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub collations: BTreeMap<String, Collation>,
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
                logins.insert(name.to_string(), needed);
            }
        }
        logins.insert(TASK_ROLE.to_owned(), databases.clone());
        let createdb: BTreeSet<String> = manifest
            .services
            .iter()
            .filter(|(name, service)| service.createdb && databases.contains(*name))
            .map(|(name, _)| name.clone())
            .collect();
        let extensions = manifest
            .services
            .iter()
            .filter(|(name, service)| !service.extensions.is_empty() && databases.contains(*name))
            .map(|(name, service)| (name.clone(), service.extensions.clone()))
            .collect();
        let renamed = manifest
            .former_databases
            .renamed
            .iter()
            .filter(|(new, former)| databases.contains(*new) && !databases.contains(*former))
            .map(|(new, former)| (new.clone(), former.clone()))
            .collect();
        Some(Self {
            port: ports.get(ServiceKind::Postgres.port()).copied(),
            psql: psql.to_path_buf(),
            databases,
            maintenance: maintenance::owners(&logins, &createdb),
            logins,
            renamed,
            createdb,
            extensions,
            collations: collations(manifest),
        })
    }

    /// Returns the SQL that renames each database of [`Self::renamed`],
    /// creates the databases and roles, gives CREATEDB to each owner role
    /// of [`Self::createdb`] and takes it from every other, sets every login
    /// role's password from `secret`, lets the logins of
    /// [`Self::maintenance`] connect to `postgres`, repairs each database of
    /// [`Self::createdb`] that an app created again, and creates
    /// [`Self::extensions`], for `psql`'s standard input.
    pub(crate) fn sql(&self, secret: &ServiceSecret) -> String {
        let mut sql = String::new();
        session_settings(&mut sql);
        self.note_unset(&mut sql);
        collation::try_icu(&self.collations, &mut sql);
        self.revoke_stale(&mut sql);
        rename::rename(&self.renamed, &mut sql);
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
            // A login role takes its owner role in the service's database,
            // and PostgreSQL checks CREATEDB on the current role.
            let createdb = if self.createdb.contains(database) {
                "CREATEDB"
            } else {
                "NOCREATEDB"
            };
            let _ = writeln!(sql, "ALTER ROLE {} {createdb};", identifier(&owner));
            create(
                &mut sql,
                format!(
                    "CREATE DATABASE {name} OWNER {} ALLOW_CONNECTIONS false{}",
                    identifier(&owner),
                    collation::order(self.collations.get(database).copied())
                ),
                format!(
                    "SELECT FROM pg_database WHERE datname = {}",
                    literal(database)
                ),
            );
            let owner = identifier(&owner);
            // A new database refuses every connection until PUBLIC has
            // lost the CONNECT that PostgreSQL gives it by default.
            retried(
                &[
                    format!("ALTER DATABASE {name} OWNER TO {owner}"),
                    format!("REVOKE CONNECT, TEMPORARY ON DATABASE {name} FROM PUBLIC"),
                    format!("GRANT CONNECT, TEMPORARY ON DATABASE {name} TO {owner}"),
                    format!("ALTER DATABASE {name} ALLOW_CONNECTIONS true"),
                ],
                &mut sql,
            );
        }
        for (role, databases) in &self.logins {
            let name = identifier(role);
            create(
                &mut sql,
                format!("CREATE ROLE {name} LOGIN"),
                format!("SELECT FROM pg_roles WHERE rolname = {}", literal(role)),
            );
            let password = literal(secret.password(role).expose_secret());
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
        maintenance::grant(&self.maintenance, &mut sql);
        self.repair(&mut sql);
        rename::reassign(&self.renamed, &mut sql);
        extensions::create(&self.extensions, &mut sql);
        sql
    }
}

/// Appends the step that runs `statements` in one transaction, and runs
/// them again, at most [`LOCK_TRIES`] times, when a session commits its
/// change of a row while one of them waits for it.
fn retried(statements: &[String], sql: &mut String) {
    let statements: Vec<String> = statements
        .iter()
        .map(|statement| literal(statement))
        .collect();
    let _ = writeln!(
        sql,
        "DO $mxv$ DECLARE statement text; tries integer := 0; BEGIN LOOP tries := tries + 1; BEGIN FOREACH statement IN ARRAY ARRAY[{}] LOOP EXECUTE statement; END LOOP; EXIT; EXCEPTION WHEN internal_error THEN IF tries >= {LOCK_TRIES} OR {NOT_CONCURRENT} THEN RAISE; END IF; END; END LOOP; END $mxv$;",
        statements.join(", ")
    );
}

/// Appends the start of a session of the superuser in `database`, which the
/// service's app owns. The app can set any default of a session there, such
/// as `role`, `default_transaction_read_only` or `search_path`, and those
/// apply to this session too. So it takes its own role back, may write and
/// resolves names only in `pg_catalog` before any other statement.
fn enter(database: &str, sql: &mut String) {
    let _ = writeln!(sql, "\\connect {}", literal(database));
    sql.push_str("SET ROLE NONE;\nSET default_transaction_read_only = off;\n");
    sql.push_str(SEARCH_PATH);
    session_settings(sql);
}

/// Appends the settings of each session of the provisioning: a statement
/// that fails leaves its text out of the server's log, psql's errors are
/// terse, notices stay quiet, names resolve only in `pg_catalog`, and the
/// [`LIMITS`] apply.
fn session_settings(sql: &mut String) {
    sql.push_str("SET log_min_error_statement = panic;\n");
    sql.push_str("\\set VERBOSITY terse\n");
    sql.push_str("SET client_min_messages = warning;\n");
    sql.push_str(SEARCH_PATH);
    sql.push_str(LIMITS);
}
