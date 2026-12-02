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
        "SELECT 'CREATE DATABASE \"db\" OWNER \"mxv-db-db\"' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'db') \\gexec",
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
    assert!(!sql.contains("DROP"), "{sql}");
    assert!(!sql.contains("\"worker\" IN DATABASE \"audit\""), "{sql}");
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
    let first_create = sql.find("CREATE ").unwrap();
    assert!(sql.find(revoke).unwrap() < first_create, "{sql}");
    assert!(sql.find(nologin).unwrap() < first_create, "{sql}");
    assert!(!sql.contains("DROP"), "{sql}");
}

#[test]
fn the_sql_revokes_each_direct_database_grant_that_the_needs_do_not_pair_before_it_creates_anything()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let pairs = "(VALUES ('mxv-task', 'audit'), ('mxv-task', 'db'), ('web', 'audit'), ('web', 'db'), ('worker', 'db'))";
    let by_owner = format!(
        "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM %I CASCADE', d.datname, r.rolname) FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles r ON r.oid = a.grantee JOIN pg_roles g ON g.oid = a.grantor WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND NOT r.rolsuper AND r.oid <> d.datdba AND (r.rolname, d.datname) NOT IN {pairs} AND (a.grantor = d.datdba OR g.rolsuper) GROUP BY d.datname, r.rolname \\gexec"
    );
    let public = "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname) FROM pg_database \\gexec";
    let first_create = sql.find("CREATE ").unwrap();
    for line in [by_owner.as_str(), public] {
        let at = sql
            .find(line)
            .unwrap_or_else(|| panic!("{line} is not in\n{sql}"));
        assert!(at < first_create, "{line} comes after a create in\n{sql}");
    }
}

#[test]
fn the_sql_ends_each_session_whose_role_the_needs_do_not_pair_with_its_database_after_the_revocations()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let terminate = "SELECT pg_terminate_backend(s.pid, 5000) FROM pg_stat_activity s JOIN pg_roles r ON r.oid = s.usesysid WHERE s.backend_type = 'client backend' AND s.pid <> pg_backend_pid() AND NOT r.rolsuper AND (r.rolname, s.datname) NOT IN (VALUES ('mxv-task', 'audit'), ('mxv-task', 'db'), ('web', 'audit'), ('web', 'db'), ('worker', 'db')) \\g /dev/null";
    let at = sql
        .find(terminate)
        .unwrap_or_else(|| panic!("{terminate} is not in\n{sql}"));
    for revocation in [
        "REVOKE %I FROM %I",
        "NOLOGIN",
        "CASCADE', d.datname",
        "FROM PUBLIC', datname",
    ] {
        assert!(
            sql.find(revocation).unwrap() < at,
            "{revocation} comes after the termination in\n{sql}"
        );
    }
    assert!(at < sql.find("CREATE ").unwrap(), "{sql}");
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
