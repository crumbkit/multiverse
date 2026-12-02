#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a fake psql and read what it saved"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{PostgresSpec, provision};
use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::provision::ProvisionError;

const MANIFEST: &str = r#"
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[service.audit]
kind = "postgres"
env = { AUDIT_URL = "{url}" }

[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S" }

[processes.web]
argv = ["web"]
needs = ["db", "audit"]

[processes.worker]
argv = ["worker"]
needs = ["db", "store"]

[processes.cache]
argv = ["cache"]
needs = ["store"]
"#;

fn spec(psql: &Path) -> PostgresSpec {
    let manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    PostgresSpec::of(&manifest, &ports, psql).unwrap()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

#[test]
fn a_spec_has_a_database_per_postgres_service_a_login_per_process_that_needs_one_and_the_task_role()
{
    let spec = spec(Path::new("/bin/psql"));
    assert_eq!(spec.port, Some(41_002));
    assert_eq!(spec.databases, set(&["audit", "db"]));
    assert_eq!(
        spec.logins,
        BTreeMap::from([
            ("mxv-task".to_owned(), set(&["audit", "db"])),
            ("web".to_owned(), set(&["audit", "db"])),
            ("worker".to_owned(), set(&["db"])),
        ])
    );
}

#[test]
fn a_manifest_without_a_postgres_service_has_no_postgres_spec() {
    let manifest = Manifest::parse(
        "[service.store]\nkind = \"dynamodb\"\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    assert_eq!(
        PostgresSpec::of(&manifest, &BTreeMap::new(), Path::new("/bin/psql")),
        None
    );
}

#[test]
fn the_sql_creates_what_is_missing_and_sets_every_password_without_dropping_anything() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    for line in [
        "SELECT 'CREATE ROLE \"mxv-db-db\" NOLOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mxv-db-db') \\gexec",
        "SELECT 'CREATE DATABASE \"db\" OWNER \"mxv-db-db\" ALLOW_CONNECTIONS false' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'db') \\gexec",
        "REVOKE CONNECT, TEMPORARY ON DATABASE \"db\" FROM PUBLIC;",
        "GRANT CONNECT, TEMPORARY ON DATABASE \"db\" TO \"mxv-db-db\";",
        "GRANT \"mxv-db-db\" TO \"worker\";",
        "ALTER ROLE \"worker\" IN DATABASE \"db\" SET role = 'mxv-db-db';",
    ] {
        assert!(
            sql.lines().any(|got| got == line),
            "{line} is not in\n{sql}"
        );
    }
    let worker = format!(
        "ALTER ROLE \"worker\" WITH LOGIN PASSWORD '{}';",
        secret.password("worker").reveal()
    );
    assert!(sql.lines().any(|got| got == worker), "{sql}");
    assert!(!sql.contains("DROP ROLE"), "{sql}");
    assert!(!sql.contains("DROP DATABASE"), "{sql}");
    assert!(!sql.contains("\"worker\" IN DATABASE \"audit\""), "{sql}");
}

#[test]
fn a_new_database_refuses_connections_until_public_has_lost_its_connect() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let create = sql.find("CREATE DATABASE \"audit\"").unwrap();
    let public = sql
        .find("REVOKE CONNECT, TEMPORARY ON DATABASE \"audit\" FROM PUBLIC;")
        .unwrap();
    let allow = sql
        .find("ALTER DATABASE \"audit\" ALLOW_CONNECTIONS true;")
        .unwrap_or_else(|| panic!("no ALLOW_CONNECTIONS true in\n{sql}"));
    assert!(create < public && public < allow, "{sql}");
    assert!(
        sql[create..].starts_with(
            "CREATE DATABASE \"audit\" OWNER \"mxv-db-audit\" ALLOW_CONNECTIONS false'"
        ),
        "{sql}"
    );
}

#[test]
fn the_sql_keeps_failing_statements_out_of_the_server_log_before_it_names_any_password() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let first = sql.lines().next().unwrap();
    assert_eq!(first, "SET log_min_error_statement = panic;");
    assert_eq!(sql.lines().nth(1), Some("\\set VERBOSITY terse"));
    let password = secret.password("worker");
    let at = sql.find(password.reveal()).unwrap();
    assert!(at > first.len(), "{sql}");
}

/// The pairs of login role and database of [`spec`].
const PAIRS: &str = "(VALUES ('mxv-task', 'audit'), ('mxv-task', 'db'), ('web', 'audit'), ('web', 'db'), ('worker', 'db'))";

/// The clauses that select each CONNECT and TEMPORARY that a database's
/// owner granted to another role that is not a superuser.
const BY_OWNER: &str = "FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles r ON r.oid = a.grantee WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND a.grantor = d.datdba AND NOT r.rolsuper AND r.oid <> d.datdba";

/// Returns where the first database or role is created in `sql`.
fn first_create(sql: &str) -> usize {
    sql.find("SELECT 'CREATE ").unwrap()
}

#[test]
fn the_sql_revokes_each_membership_and_login_that_the_needs_no_longer_name() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let revoke = "SELECT format('REVOKE %I FROM %I', g.rolname, m.rolname) FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, 7) = 'mxv-db-' AND (m.rolname, g.rolname) NOT IN (VALUES ('mxv-task', 'mxv-db-audit'), ('mxv-task', 'mxv-db-db'), ('web', 'mxv-db-audit'), ('web', 'mxv-db-db'), ('worker', 'mxv-db-db')) \\gexec";
    let nologin = "SELECT format('ALTER ROLE %I NOLOGIN', rolname) FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, 3) <> 'pg_' AND rolname NOT IN ('mxv-task', 'web', 'worker') \\gexec";
    for line in [revoke, nologin] {
        assert!(
            sql.lines().any(|got| got == line),
            "{line} is not in\n{sql}"
        );
    }
    // The revocations come before the first create, so a statement that
    // fails later cannot leave stale access behind.
    assert!(sql.find(revoke).unwrap() < first_create(&sql), "{sql}");
    assert!(sql.find(nologin).unwrap() < first_create(&sql), "{sql}");
}

#[test]
fn the_sql_records_each_login_role_that_loses_a_membership_its_login_or_a_direct_grant_and_revokes_them_in_one_transaction()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let lines = [
        "BEGIN;".to_owned(),
        "CREATE TEMPORARY TABLE mxv_lost (rolname name NOT NULL);".to_owned(),
        "INSERT INTO pg_temp.mxv_lost SELECT m.rolname FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, 7) = 'mxv-db-' AND (m.rolname, g.rolname) NOT IN (VALUES ('mxv-task', 'mxv-db-audit'), ('mxv-task', 'mxv-db-db'), ('web', 'mxv-db-audit'), ('web', 'mxv-db-db'), ('worker', 'mxv-db-db'));".to_owned(),
        "INSERT INTO pg_temp.mxv_lost SELECT rolname FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, 3) <> 'pg_' AND rolname NOT IN ('mxv-task', 'web', 'worker');".to_owned(),
        format!(
            "INSERT INTO pg_temp.mxv_lost SELECT r.rolname {BY_OWNER} AND (r.rolname, d.datname) NOT IN {PAIRS};"
        ),
    ];
    let first_revoke = sql.find("SELECT format('REVOKE").unwrap();
    let mut last = 0;
    for line in &lines {
        let at = sql
            .find(line.as_str())
            .unwrap_or_else(|| panic!("{line} is not in\n{sql}"));
        assert!(
            at >= last && at < first_revoke,
            "{line} is out of order in\n{sql}"
        );
        last = at;
    }
    // The transaction commits every revocation together before any session
    // ends, so a statement that fails leaves the roles to record again.
    let commit = sql.find("COMMIT;").unwrap();
    let terminate = sql.find("pg_terminate_backend").unwrap();
    assert!(
        sql.find("ALTER ROLE %I NOLOGIN").unwrap() < commit && commit < terminate,
        "{sql}"
    );
    assert!(sql.contains("DROP TABLE pg_temp.mxv_lost;"), "{sql}");
}

#[test]
fn the_sql_revokes_each_passed_on_and_direct_grant_every_grant_option_and_public_before_and_after_the_terminations()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let by_owner = format!(
        "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) {BY_OWNER} AND (r.rolname, d.datname) NOT IN {PAIRS} GROUP BY d.datname, r.rolname \\gexec"
    );
    let option = format!(
        "SELECT format('REVOKE GRANT OPTION FOR CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) {BY_OWNER} AND a.is_grantable GROUP BY d.datname, r.rolname \\gexec"
    );
    let public = "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname) FROM pg_database \\gexec";
    let passed = "WITH RECURSIVE acl AS (SELECT d.datname, a.grantor, a.grantee, a.privilege_type FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND a.grantor <> d.datdba), passed AS (SELECT datname, grantor, grantee, privilege_type, 1 AS depth FROM acl UNION ALL SELECT c.datname, c.grantor, c.grantee, c.privilege_type, p.depth + 1 FROM passed p JOIN acl c ON c.datname = p.datname AND c.privilege_type = p.privilege_type AND c.grantor = p.grantee) SELECT format('SET ROLE %I; REVOKE %s ON DATABASE %I FROM %s; RESET ROLE', g.rolname, p.privilege_type, p.datname, CASE p.grantee WHEN 0 THEN 'PUBLIC' ELSE quote_ident(r.rolname) END) FROM passed p JOIN pg_roles g ON g.oid = p.grantor LEFT JOIN pg_roles r ON r.oid = p.grantee WHERE NOT g.rolsuper GROUP BY p.datname, g.rolname, p.grantee, r.rolname, p.privilege_type ORDER BY max(p.depth) DESC \\gexec";
    // A grant that a role passed on is revoked as that role, before the
    // grant option it used goes.
    assert!(
        sql.find(passed)
            .is_some_and(|at| at < sql.find(option.as_str()).unwrap()),
        "{sql}"
    );
    let terminate = sql.find("pg_terminate_backend").unwrap();
    for line in [passed, by_owner.as_str(), option.as_str(), public] {
        let at: Vec<usize> = sql.match_indices(line).map(|(at, _)| at).collect();
        assert_eq!(at.len(), 2, "{line} is not in\n{sql} twice");
        assert!(at[0] < terminate && terminate < at[1], "{line} in\n{sql}");
        assert!(
            at[1] < first_create(&sql),
            "{line} comes after a create in\n{sql}"
        );
    }
    // Only grants that the owner made are selected, since a REVOKE as the
    // owner cannot take away one that a superuser made in its place.
    assert!(!sql.contains("rolsuper)"), "{sql}");
}

#[test]
fn the_sql_ends_every_session_of_a_role_that_lost_access_and_each_unpaired_session_after_the_revocations()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let terminate = format!(
        "SELECT pg_terminate_backend(s.pid, 5000) FROM pg_stat_activity s JOIN pg_roles r ON r.oid = s.usesysid WHERE s.backend_type = 'client backend' AND s.pid <> pg_backend_pid() AND NOT r.rolsuper AND (r.rolname IN (SELECT rolname FROM pg_temp.mxv_lost) OR (r.rolname, s.datname) NOT IN {PAIRS}) \\g /dev/null"
    );
    let at = sql
        .find(terminate.as_str())
        .unwrap_or_else(|| panic!("{terminate} is not in\n{sql}"));
    for revocation in [
        "REVOKE %I FROM %I",
        "NOLOGIN",
        "CASCADE', d.datname",
        "GRANT OPTION FOR",
        "FROM PUBLIC', datname",
    ] {
        assert!(
            sql.find(revocation).unwrap() < at,
            "{revocation} comes after the termination in\n{sql}"
        );
    }
    assert!(at < first_create(&sql), "{sql}");
}

/// Writes a fake `psql` in `dir` that saves its arguments, some of its
/// environment and its input, and exits with `exit`.
fn psql(dir: &Path, exit: u8) -> std::path::PathBuf {
    let path = dir.join("psql");
    let saved = dir.display();
    fs::write(
        &path,
        format!(
            "#!/bin/sh\necho \"$*\" > {saved}/args\necho \"$PGUSER $PGHOST $PGPORT $PGDATABASE $PGPASSWORD\" > {saved}/env\ncat > {saved}/input\nexit {exit}\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn provisioning_runs_psql_as_the_superuser_with_the_password_in_its_environment_and_the_sql_on_its_input()
 {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(&psql(dir.path(), 0));
    let secret = ServiceSecret::from_bytes([5; 32]);
    let mut lines = Vec::new();
    provision(&spec, Some(&secret), deadline(), &mut |line| {
        lines.push(line.to_owned())
    })
    .unwrap();
    let args = fs::read_to_string(dir.path().join("args")).unwrap();
    assert_eq!(args.trim(), "-X -q -v ON_ERROR_STOP=1 -f -");
    let env = fs::read_to_string(dir.path().join("env")).unwrap();
    let password = secret.password("mxv-admin");
    assert_eq!(
        env.trim(),
        format!("mxv-admin 127.0.0.1 41002 postgres {}", password.reveal())
    );
    let input = fs::read_to_string(dir.path().join("input")).unwrap();
    assert_eq!(input, spec.sql(&secret));
    assert_eq!(lines, ["databases audit, db and their roles exist"]);
}

#[test]
fn provisioning_without_a_secret_fails_and_runs_no_psql() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(&psql(dir.path(), 0));
    let error = provision(&spec, None, deadline(), &mut |_| {}).unwrap_err();
    assert!(matches!(error, ProvisionError::NoSecret), "{error}");
    assert!(!dir.path().join("args").exists());
}

#[test]
fn a_psql_that_fails_fails_the_provisioning_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = psql(dir.path(), 3);
    let spec = spec(&path);
    let secret = ServiceSecret::from_bytes([5; 32]);
    let error = provision(&spec, Some(&secret), deadline(), &mut |_| {}).unwrap_err();
    assert!(
        matches!(&error, ProvisionError::Postgres { message } if message.contains(&path.display().to_string())),
        "{error}"
    );
}
