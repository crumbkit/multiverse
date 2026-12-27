//! The repair of a service's own database that an app dropped and created
//! again, which a login of a service with `createdb` can do over the
//! database `postgres`.
//!
//! PostgreSQL deletes the role settings of a database with it, so in the new
//! one each login acts as itself, and no other login can use its tables. The
//! sign of such a database is that it exists and one of its logins lacks the
//! role setting that a run of the provisioning gives it. `mxv up` and
//! `mxv run` ask for it with [`recreated`] before they start the services,
//! and run the provisioning again when a database has it.
//!
//! That run sets the roles, the access and the extensions as every run does.
//! Two steps here do the rest. The first ends the sessions of the logins
//! whose setting was missing at the start of the run, because an open session
//! goes on as the bare login. The second gives what the logins own in the
//! database to its owner role. It looks at the ownership and at no setting,
//! so a run that dies between the two is finished by the next one. The run
//! sets the role of each login in a statement of its own. When it dies after
//! the first of them and before the first step here, the next run no longer
//! sees which logins lacked their setting before, so an open session of such a
//! login stays until it closes.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::Duration;

use super::rename::listed_databases;
use super::{PostgresSpec, enter};
use crate::disk::service_data::ServiceSecret;
use crate::service::native::postgres::{group, identifier, literal};

/// How long the question for the sign may take. `mxv up` and `mxv run` wait
/// for the answer, and a later one asks again, so it is short.
const SIGN_WAIT: Duration = Duration::from_secs(2);

/// The temporary table of the provisioning's first session that holds each
/// login, with the database, whose role setting was missing when the run
/// started.
const UNSET: &str = "pg_temp.mxv_unset";

/// Returns the databases of `spec` with `createdb` that exist while one of
/// their logins lacks its role setting there, which the cluster of `spec`
/// tells its superuser, whose password derives from `secret`. It asks
/// nothing for a spec without such a database, and returns none when the
/// cluster does not answer within [`SIGN_WAIT`].
pub(crate) fn recreated(spec: &PostgresSpec, secret: &ServiceSecret) -> BTreeSet<String> {
    let (Some(port), Some(unset)) = (spec.port, spec.unset()) else {
        return BTreeSet::new();
    };
    let query = format!("SELECT DISTINCT d.datname {unset}");
    listed_databases(&spec.psql, port, secret, &query, &spec.createdb, SIGN_WAIT)
}

impl PostgresSpec {
    /// Returns the logins that may use `database`, in the order of their
    /// names.
    fn logins_of<'a>(&'a self, database: &'a str) -> impl Iterator<Item = &'a str> {
        self.logins
            .iter()
            .filter(move |(_, databases)| databases.contains(database))
            .map(|(role, _)| role.as_str())
    }

    /// Returns the `FROM` and `WHERE` clauses that select each login `r` and
    /// database `d` of [`Self::createdb`] that both exist while the login
    /// lacks the owner role as its setting there, or `None` without such a
    /// service.
    fn unset(&self) -> Option<String> {
        let settings: Vec<String> = self
            .createdb
            .iter()
            .flat_map(|database| {
                let setting = literal(&format!("role={}", group(database)));
                self.logins_of(database).map(move |role| {
                    format!("({}, {}, {setting})", literal(role), literal(database))
                })
            })
            .collect();
        (!settings.is_empty()).then(|| {
            format!(
                "FROM (VALUES {}) n (login, database, setting) JOIN pg_database d ON d.datname = n.database JOIN pg_roles r ON r.rolname = n.login WHERE NOT EXISTS (SELECT FROM pg_db_role_setting s WHERE s.setdatabase = d.oid AND s.setrole = r.oid AND n.setting = ANY (s.setconfig))",
                settings.join(", ")
            )
        })
    }

    /// Appends the statement that notes in [`UNSET`] which logins lack their
    /// role setting, before the run sets any.
    pub(super) fn note_unset(&self, sql: &mut String) {
        if let Some(unset) = self.unset() {
            let _ = writeln!(
                sql,
                "CREATE TEMPORARY TABLE {UNSET} AS SELECT r.rolname, d.datname {unset};"
            );
        }
    }

    /// Appends the SQL that ends each session of a login of [`UNSET`] in its
    /// database, and then gives the objects that logins own in a database of
    /// [`Self::createdb`] to its owner role, of which each of them is a
    /// member. It runs in the run's first session, after every login role
    /// has its setting. psql's `\if` opens a session in the app's database
    /// only when a login owns something there, so a run that has nothing to
    /// repair opens none and ends no session.
    pub(super) fn repair(&self, sql: &mut String) {
        if self.createdb.is_empty() {
            return;
        }
        Self::terminate(
            sql,
            &format!(
                "SELECT a.pid FROM pg_stat_activity a JOIN {UNSET} u ON u.rolname = a.usename AND u.datname = a.datname WHERE a.backend_type = 'client backend'"
            ),
            "",
        );
        // Every check runs before the first session in an app's database.
        for (at, database) in self.createdb.iter().enumerate() {
            let logins: Vec<String> = self.logins_of(database).map(literal).collect();
            let _ = writeln!(
                sql,
                "SELECT EXISTS (SELECT FROM pg_shdepend s JOIN pg_database d ON d.oid = s.dbid JOIN pg_roles r ON r.oid = s.refobjid WHERE s.refclassid = 'pg_authid'::regclass AND s.deptype = 'o' AND d.datname = {} AND r.rolname IN ({})) AS mxv_owned_{at} \\gset",
                literal(database),
                logins.join(", ")
            );
        }
        for (at, database) in self.createdb.iter().enumerate() {
            let logins: Vec<String> = self.logins_of(database).map(identifier).collect();
            let _ = writeln!(sql, "\\if :mxv_owned_{at}");
            enter(database, sql);
            let _ = writeln!(
                sql,
                "REASSIGN OWNED BY {} TO {};",
                logins.join(", "),
                identifier(&group(database))
            );
            sql.push_str("\\endif\n");
        }
    }
}
