//! The move of a checkout's database from its former name to its prefixed
//! name, and the warnings about a former database that stays.
//!
//! A postgres service that one checkout alone declared had the database
//! `<service>` before the workspace gained its second checkout, or before
//! mxv gave a checkout's postgres service its prefix. Its database is now
//! `<prefix>-<service>`. Each run of `mxv-provision`, after the revocation
//! step has ended every session that a process role holds in a database
//! that its needs no longer pair it with, and before it creates any
//! database, renames `<former>` to `<new>` when `<former>` exists and
//! `<new>` does not. The step that sets up each database then makes the
//! new group role its owner, and a last step gives the new group every
//! object inside it that the former group role `mxv-db-<former>` owns,
//! so the app's processes keep their tables. That step also gives the
//! new group the default privileges of the former, and drops what the
//! former group still has in the database. A rename that fails, such as
//! for a superuser's session that is still on `<former>`, fails the run
//! and changes nothing. Each later run tries again, and fails the same
//! way until a person closes that session. No step drops a database or a
//! role.
//!
//! A former database that a run leaves, because `<new>` already existed,
//! and a database whose service several checkouts declare, which mxv
//! cannot give to one of them, keep their data. `mxv up` names each one
//! that exists in a warning.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use secrecy::ExposeSecret;

use crate::disk::service_data::ServiceSecret;
use crate::manifest::FormerDatabases;
use crate::name::WorkspaceName;
use crate::process::{self, Ran};
use crate::service::HOST;
use crate::service::native::postgres::{SUPERUSER, group, identifier, literal};

/// How long a query of the cluster's databases for a warning may take.
const QUERY_WAIT: Duration = Duration::from_secs(10);

/// Appends the statement that renames each former database of `renamed`,
/// by new name, to its new name while the former exists and the new does
/// not.
pub(super) fn rename(renamed: &BTreeMap<String, String>, sql: &mut String) {
    for (new, former) in renamed {
        let _ = writeln!(
            sql,
            "SELECT {} WHERE EXISTS (SELECT FROM pg_database WHERE datname = {}) AND NOT EXISTS (SELECT FROM pg_database WHERE datname = {}) \\gexec",
            literal(&format!(
                "ALTER DATABASE {} RENAME TO {}",
                identifier(former),
                identifier(new)
            )),
            literal(former),
            literal(new)
        );
    }
}

/// Appends, for each database of `renamed` whose former database is gone
/// and whose former group role exists, a session in the new database that
/// gives the new group every object the former group owns there. psql's
/// `\if` skips the session when there is nothing to move, so a run opens
/// one only while the former group exists.
pub(super) fn reassign(renamed: &BTreeMap<String, String>, sql: &mut String) {
    for (new, former) in renamed {
        let _ = writeln!(
            sql,
            "SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = {}) AND NOT EXISTS (SELECT FROM pg_database WHERE datname = {}) AS mxv_moved \\gset",
            literal(&group(former)),
            literal(former)
        );
        sql.push_str("\\if :mxv_moved\n");
        let _ = writeln!(sql, "\\connect {}", literal(new));
        super::session_settings(sql);
        let _ = writeln!(
            sql,
            "REASSIGN OWNED BY {} TO {};",
            identifier(&group(former)),
            identifier(&group(new))
        );
        default_privileges(&group(former), &group(new), sql);
        let _ = writeln!(sql, "DROP OWNED BY {};", identifier(&group(former)));
        sql.push_str("\\endif\n");
    }
}

/// Appends the statements that give `new` each default privilege that
/// `former` set in the current database, which `REASSIGN OWNED` leaves
/// with `former`, so the objects that `new` creates get the grants that
/// `former`'s got. A global entry replaces PostgreSQL's built-in defaults,
/// so its copy first revokes everything from PUBLIC and from `new`; an
/// entry for one schema only adds grants. A grant to `former` itself goes
/// to `new`. The `DROP OWNED` that follows removes `former`'s entries, so
/// a later run copies nothing.
fn default_privileges(former: &str, new: &str, sql: &mut String) {
    let kind = "CASE d.defaclobjtype WHEN 'r' THEN 'TABLES' WHEN 'S' THEN 'SEQUENCES' WHEN 'f' THEN 'FUNCTIONS' WHEN 'T' THEN 'TYPES' WHEN 'n' THEN 'SCHEMAS' WHEN 'L' THEN 'LARGE OBJECTS' END";
    let (former, new) = (literal(former), literal(new));
    let _ = writeln!(
        sql,
        "SELECT statement FROM (SELECT d.oid, 0 AS step, format('ALTER DEFAULT PRIVILEGES FOR ROLE %I REVOKE ALL ON %s FROM PUBLIC, %I', {new}, {kind}, {new}) AS statement FROM pg_default_acl d WHERE d.defaclrole = (SELECT oid FROM pg_roles WHERE rolname = {former}) AND d.defaclnamespace = 0 AND {kind} IS NOT NULL UNION ALL SELECT d.oid, 1, format('ALTER DEFAULT PRIVILEGES FOR ROLE %I%s GRANT %s ON %s TO %s%s', {new}, CASE WHEN d.defaclnamespace = 0 THEN '' ELSE ' IN SCHEMA ' || d.defaclnamespace::regnamespace::text END, a.privilege_type, {kind}, CASE WHEN a.grantee = 0 THEN 'PUBLIC' WHEN a.grantee = d.defaclrole THEN quote_ident({new}) ELSE a.grantee::regrole::text END, CASE WHEN a.is_grantable THEN ' WITH GRANT OPTION' ELSE '' END) FROM pg_default_acl d CROSS JOIN LATERAL aclexplode(d.defaclacl) a WHERE d.defaclrole = (SELECT oid FROM pg_roles WHERE rolname = {former}) AND {kind} IS NOT NULL) moved ORDER BY oid, step \\gexec"
    );
}

/// Returns which of `names` are databases of the cluster on `port`, which
/// the host's `psql` at `psql` asks as the superuser, whose password
/// derives from `secret`. A query that fails returns none, so a warning
/// that depends on it is left out.
pub(crate) fn existing_databases(
    psql: &Path,
    port: u16,
    secret: &ServiceSecret,
    names: &BTreeSet<String>,
) -> BTreeSet<String> {
    if names.is_empty() {
        return BTreeSet::new();
    }
    let listed: Vec<String> = names.iter().map(|name| literal(name)).collect();
    let query = format!(
        "SELECT datname FROM pg_database WHERE datname IN ({})",
        listed.join(", ")
    );
    listed_databases(psql, port, secret, &query, names)
}

/// Returns the databases of `names` that `query` lists, one on each line,
/// when the host's `psql` at `psql` asks the cluster on `port` as the
/// superuser, whose password derives from `secret`. A query that fails or
/// takes longer than [`QUERY_WAIT`] returns none.
pub(super) fn listed_databases(
    psql: &Path,
    port: u16,
    secret: &ServiceSecret,
    query: &str,
    names: &BTreeSet<String>,
) -> BTreeSet<String> {
    let words: Vec<String> = [
        psql.display().to_string().as_str(),
        "-X",
        "-q",
        "-tA",
        "-v",
        "ON_ERROR_STOP=1",
        "-c",
        query,
    ]
    .map(str::to_owned)
    .to_vec();
    let env: Vec<(String, String)> = [
        ("PGHOST", HOST.to_owned()),
        ("PGPORT", port.to_string()),
        ("PGUSER", SUPERUSER.to_owned()),
        ("PGDATABASE", "postgres".to_owned()),
        (
            "PGPASSWORD",
            secret.password(SUPERUSER).expose_secret().to_owned(),
        ),
        ("PGCONNECT_TIMEOUT", "10".to_owned()),
    ]
    .map(|(variable, value)| (variable.to_owned(), value))
    .to_vec();
    match process::run_command_in(&words, Path::new("/"), Some(&env), QUERY_WAIT, true) {
        Ran::Exited {
            success: true,
            stdout,
        } => String::from_utf8_lossy(&stdout)
            .lines()
            .filter(|line| names.contains(*line))
            .map(str::to_owned)
            .collect(),
        Ran::Exited { .. } | Ran::Unstartable | Ran::TimedOut => BTreeSet::new(),
    }
}

/// Returns the warnings of `mxv up` for the former databases of `former`
/// that `existing` holds, in the workspace `workspace`: each database
/// whose service several checkouts declare, and each former database that stayed
/// beside its new one.
pub(crate) fn warnings(
    former: &FormerDatabases,
    existing: &BTreeSet<String>,
    workspace: &WorkspaceName,
) -> Vec<String> {
    let removed = format!("`mxv remove {workspace}` deletes it with the workspace");
    let mut found = Vec::new();
    for (name, shared) in &former.shared {
        if !existing.contains(name) {
            continue;
        }
        let databases: Vec<String> = shared
            .databases
            .iter()
            .map(|database| format!("`{database}`"))
            .collect();
        found.push(format!(
            "the checkouts {} {} declare the postgres service `{name}`, so mxv cannot tell which of them the database `{name}` belongs to. Each now has its own database, {}, which start empty. The database `{name}` keeps its data and no process uses it; {removed}",
            joined(&shared.checkouts),
            if shared.checkouts.len() == 2 { "both" } else { "all" },
            joined(&databases)
        ));
    }
    for (new, name) in &former.renamed {
        if existing.contains(name) {
            found.push(format!(
                "the database `{name}` still exists beside `{new}`, which took its place as the database of a checkout's postgres service, so mxv did not rename it and `{new}` holds none of its data. The database `{name}` keeps its data and no process uses it; {removed}"
            ));
        }
    }
    found
}

/// Returns `words` as a person lists them: `a`, `a and b`, or
/// `a, b and c`.
fn joined(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
