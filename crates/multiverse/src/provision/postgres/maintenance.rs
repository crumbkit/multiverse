//! The access to the maintenance database `postgres` of the login roles
//! whose service sets `createdb`.
//!
//! PostgreSQL creates and drops a database over a connection to another
//! one, and many tools always use `postgres` for it. Such a login gets
//! CONNECT there, and takes the owner role of its service in its sessions
//! there, because CREATEDB is an attribute of the owner role that no member
//! inherits. A login that needs several services with `createdb` takes the
//! owner role of the first of them by name.
//!
//! The provisioning works in `postgres` as the superuser, so a role must
//! not leave anything there that the superuser's session could run. Before
//! the first grant, PUBLIC loses CREATE on the schema `public`, which it
//! holds in a cluster whose data comes from PostgreSQL 14 or older, and
//! EXECUTE on the functions that create a large object, which PostgreSQL
//! gives to every role. `PostgresSpec::revoke_stale` revokes TEMPORARY from
//! PUBLIC on every database.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::service::native::postgres::{group, identifier, literal};

/// The database that every cluster holds and that the provisioning's own
/// session works in.
pub(super) const MAINTENANCE: &str = "postgres";

/// Returns, for each login of `logins` that may use a database of
/// `createdb`, the first such database by name.
pub(super) fn owners(
    logins: &BTreeMap<String, BTreeSet<String>>,
    createdb: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    logins
        .iter()
        .filter_map(|(role, databases)| {
            let first = databases.intersection(createdb).next()?;
            Some((role.clone(), first.clone()))
        })
        .collect()
}

/// Appends the SQL that lets each login of `owners` connect to
/// [`MAINTENANCE`] in the owner role of its database, and that resets the
/// role which any other login still takes there. Each role is set before
/// CONNECT is granted, so no login connects without it.
pub(super) fn grant(owners: &BTreeMap<String, String>, sql: &mut String) {
    let logins: Vec<String> = owners.keys().map(|role| literal(role)).collect();
    let _ = writeln!(
        sql,
        "SELECT format('ALTER ROLE %I IN DATABASE %I RESET role', r.rolname, d.datname) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase JOIN pg_roles r ON r.oid = s.setrole WHERE d.datname = {} AND NOT r.rolsuper AND r.rolname <> ALL (ARRAY[{}]::name[]) AND EXISTS (SELECT FROM unnest(s.setconfig) c WHERE starts_with(c, 'role=')) \\gexec",
        literal(MAINTENANCE),
        logins.join(", ")
    );
    if owners.is_empty() {
        return;
    }
    // A login may hold the row of this schema in an open transaction, with a
    // GRANT that grants nothing, so the run changes the row only when it has
    // to. No login can hold the rows of the functions below, since none has
    // a privilege on them once PUBLIC lost its own.
    sql.push_str("SELECT 'REVOKE CREATE ON SCHEMA public FROM PUBLIC' WHERE EXISTS (SELECT FROM pg_namespace n CROSS JOIN LATERAL aclexplode(n.nspacl) a WHERE n.nspname = 'public' AND a.grantee = 0 AND a.privilege_type = 'CREATE') \\gexec\n");
    sql.push_str("REVOKE EXECUTE ON FUNCTION lo_create(oid), lo_creat(integer), lo_from_bytea(oid, bytea) FROM PUBLIC;\n");
    for (role, database) in owners {
        let _ = writeln!(
            sql,
            "ALTER ROLE {} IN DATABASE {} SET role = {};",
            identifier(role),
            identifier(MAINTENANCE),
            literal(&group(database))
        );
    }
    let roles: Vec<String> = owners.keys().map(|role| identifier(role)).collect();
    super::retried(
        &[format!(
            "GRANT CONNECT ON DATABASE {} TO {}",
            identifier(MAINTENANCE),
            roles.join(", ")
        )],
        sql,
    );
}
