#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a fake psql and read what it saved"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use secrecy::ExposeSecret;

use super::{PostgresSpec, provision};
use crate::disk::service_data::ServiceSecret;
use crate::manifest::Manifest;
use crate::provision::ProvisionError;
use crate::service::{Collation, Extension};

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
        &retried("db"),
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
        secret.password("worker").expose_secret()
    );
    assert!(sql.lines().any(|got| got == worker), "{sql}");
    assert!(!sql.contains("DROP ROLE"), "{sql}");
    assert!(!sql.contains("DROP DATABASE"), "{sql}");
    assert!(!sql.contains("\"worker\" IN DATABASE \"audit\""), "{sql}");
}

#[test]
fn the_sql_gives_createdb_to_the_owner_role_of_a_service_that_sets_it_and_takes_it_from_every_other()
 {
    let text = MANIFEST.replace(
        "[service.db]\nkind = \"postgres\"\n",
        "[service.db]\nkind = \"postgres\"\ncreatedb = true\n",
    );
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    let spec = PostgresSpec::of(&manifest, &ports, Path::new("/bin/psql")).unwrap();
    assert_eq!(spec.createdb, set(&["db"]));
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    let lines: Vec<&str> = sql.lines().collect();
    for (database, attribute) in [("db", "CREATEDB"), ("audit", "NOCREATEDB")] {
        let created = format!(
            "SELECT 'CREATE ROLE \"mxv-db-{database}\" NOLOGIN' WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mxv-db-{database}') \\gexec"
        );
        let altered = format!("ALTER ROLE \"mxv-db-{database}\" {attribute};");
        let at = |line: &str| lines.iter().position(|got| *got == line);
        let (Some(created), Some(altered)) = (at(&created), at(&altered)) else {
            panic!("{database} has no {attribute} after its role is created in\n{sql}");
        };
        assert!(created < altered, "{sql}");
    }
    assert!(!sql.contains("\"web\" CREATEDB"), "{sql}");
    assert!(!sql.contains("\"mxv-task\" CREATEDB"), "{sql}");
}

#[test]
fn a_provision_argument_without_createdb_gives_no_owner_role_createdb() {
    // A spec that gives no owner role CREATEDB writes no `createdb`, so the
    // argument of a workspace that sets none stays as it was.
    let value = serde_json::to_value(spec(Path::new("/bin/psql"))).unwrap();
    assert!(value.get("createdb").is_none(), "{value}");
    assert!(value.get("maintenance").is_none(), "{value}");
    let spec: PostgresSpec = serde_json::from_value(value).unwrap();
    assert!(spec.createdb.is_empty());
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    assert!(!sql.contains(" CREATEDB;"), "{sql}");
    for database in ["db", "audit"] {
        let line = format!("ALTER ROLE \"mxv-db-{database}\" NOCREATEDB;");
        assert!(sql.lines().any(|got| got == line), "{line} in\n{sql}");
    }
}

/// Returns the spec of [`MANIFEST`] in which each service of `services`
/// sets `createdb`.
fn createdb_spec(services: &[&str]) -> PostgresSpec {
    let mut text = MANIFEST.to_owned();
    for service in services {
        let kind = format!("[service.{service}]\nkind = \"postgres\"\n");
        assert!(text.contains(&kind), "{text}");
        text = text.replace(&kind, &format!("{kind}createdb = true\n"));
    }
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    PostgresSpec::of(&manifest, &ports, Path::new("/bin/psql")).unwrap()
}

/// Returns `pairs` as a map.
fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(role, database)| ((*role).to_owned(), (*database).to_owned()))
        .collect()
}

#[test]
fn each_login_that_needs_a_createdb_service_takes_the_owner_role_of_the_first_by_name_in_postgres()
{
    assert_eq!(spec(Path::new("/bin/psql")).maintenance, map(&[]));
    // `worker` needs `db` alone, so `audit` gives it nothing.
    assert_eq!(
        createdb_spec(&["audit"]).maintenance,
        map(&[("mxv-task", "audit"), ("web", "audit")])
    );
    assert_eq!(
        createdb_spec(&["db", "audit"]).maintenance,
        map(&[("mxv-task", "audit"), ("web", "audit"), ("worker", "db")])
    );
}

#[test]
fn the_sql_closes_postgres_to_public_and_sets_each_role_there_before_it_grants_connect() {
    let sql = createdb_spec(&["audit"]).sql(&ServiceSecret::from_bytes([5; 32]));
    let at = positions(
        &sql,
        &[
            "ALTER ROLE \"web\" IN DATABASE \"audit\" SET role = 'mxv-db-audit';",
            "\nSELECT 'REVOKE CREATE ON SCHEMA public FROM PUBLIC' WHERE EXISTS (SELECT FROM pg_namespace n CROSS JOIN LATERAL aclexplode(n.nspacl) a WHERE n.nspname = 'public' AND a.grantee = 0 AND a.privilege_type = 'CREATE') \\gexec\n",
            "\nREVOKE EXECUTE ON FUNCTION lo_create(oid), lo_creat(integer), lo_from_bytea(oid, bytea) FROM PUBLIC;\n",
            "\nALTER ROLE \"mxv-task\" IN DATABASE \"postgres\" SET role = 'mxv-db-audit';\n",
            "\nALTER ROLE \"web\" IN DATABASE \"postgres\" SET role = 'mxv-db-audit';\n",
            "ARRAY['GRANT CONNECT ON DATABASE \"postgres\" TO \"mxv-task\", \"web\"']",
        ],
    );
    assert!(at.is_sorted(), "{sql}");
    assert_eq!(sql.matches("CONNECT ON DATABASE \"postgres\"").count(), 1);
    assert!(
        !sql.contains("\"worker\" IN DATABASE \"postgres\""),
        "{sql}"
    );
}

#[test]
fn the_sql_keeps_the_grant_and_sessions_in_postgres_of_a_login_that_still_needs_a_createdb_service()
{
    let sql = createdb_spec(&["audit"]).sql(&ServiceSecret::from_bytes([5; 32]));
    let pairs = PAIRS.replace(
        "('worker', 'db'))",
        "('worker', 'db'), ('mxv-task', 'postgres'), ('web', 'postgres'))",
    );
    for clause in [
        format!("(r.rolname, d.datname) NOT IN {pairs}"),
        format!("(r.rolname, s.datname) NOT IN {pairs}"),
    ] {
        assert!(sql.contains(&clause), "{clause} is not in\n{sql}");
    }
    // Neither clause appears with other pairs, and no group role is named
    // after `postgres`.
    assert!(!sql.contains(PAIRS), "{sql}");
    assert!(!sql.contains("mxv-db-postgres"), "{sql}");
}

#[test]
fn the_sql_without_createdb_opens_postgres_to_no_login_and_resets_the_role_that_one_had_there() {
    let reset = |kept: &str| {
        format!(
            "SELECT format('ALTER ROLE %I IN DATABASE %I RESET role', r.rolname, d.datname) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase JOIN pg_roles r ON r.oid = s.setrole WHERE d.datname = 'postgres' AND NOT r.rolsuper AND r.rolname <> ALL (ARRAY[{kept}]::name[]) AND EXISTS (SELECT FROM unnest(s.setconfig) c WHERE starts_with(c, 'role=')) \\gexec"
        )
    };
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    assert!(sql.lines().any(|line| line == reset("")), "{sql}");
    assert!(!sql.contains("DATABASE \"postgres\""), "{sql}");
    let sql = createdb_spec(&["audit"]).sql(&secret);
    let kept = reset("'mxv-task', 'web'");
    assert!(sql.lines().any(|line| line == kept), "{sql}");
}

/// Returns the step that sets the owner of `database`, takes PUBLIC's
/// access to it, grants it to the owner and lets it accept connections,
/// in one transaction, and runs the four statements again when a session
/// commits a change to the database's row while a statement waits for it.
/// Any other internal error stops the run.
fn retried(database: &str) -> String {
    format!(
        "DO $mxv$ DECLARE statement text; tries integer := 0; BEGIN LOOP tries := tries + 1; BEGIN FOREACH statement IN ARRAY ARRAY['ALTER DATABASE \"{database}\" OWNER TO \"mxv-db-{database}\"', 'REVOKE CONNECT, TEMPORARY ON DATABASE \"{database}\" FROM PUBLIC', 'GRANT CONNECT, TEMPORARY ON DATABASE \"{database}\" TO \"mxv-db-{database}\"', 'ALTER DATABASE \"{database}\" ALLOW_CONNECTIONS true'] LOOP EXECUTE statement; END LOOP; EXIT; EXCEPTION WHEN internal_error THEN IF tries >= 20 OR (SQLSTATE = 'XX000' AND SQLERRM NOT IN ('tuple concurrently updated', 'tuple concurrently deleted')) THEN RAISE; END IF; END; END LOOP; END $mxv$;"
    )
}

#[test]
fn a_new_database_refuses_connections_until_public_has_lost_its_connect() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let create = sql.find("CREATE DATABASE \"audit\"").unwrap();
    let step = retried("audit");
    let step_at = sql
        .find(step.as_str())
        .unwrap_or_else(|| panic!("{step} is not in\n{sql}"));
    assert!(create < step_at, "{sql}");
    // PUBLIC loses its CONNECT before the database accepts connections.
    assert!(
        step.find("FROM PUBLIC").unwrap() < step.find("ALLOW_CONNECTIONS true").unwrap(),
        "{step}"
    );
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
    let at = sql.find(password.expose_secret()).unwrap();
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

/// The selection of the memberships and logins that [`spec`]'s needs no
/// longer name.
const MEMBERSHIPS_AND_LOGINS: &str = "SELECT format('REVOKE %I FROM %I', g.rolname, m.rolname) FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, 7) = 'mxv-db-' AND (m.rolname, g.rolname) NOT IN (VALUES ('mxv-task', 'mxv-db-audit'), ('mxv-task', 'mxv-db-db'), ('web', 'mxv-db-audit'), ('web', 'mxv-db-db'), ('worker', 'mxv-db-db')) UNION ALL SELECT format('ALTER ROLE %I NOLOGIN', rolname) FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, 3) <> 'pg_' AND rolname NOT IN ('mxv-task', 'web', 'worker')";

/// The selection of PUBLIC's revocation on every database.
const PUBLIC: &str = "SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname) FROM pg_database";

#[test]
fn the_sql_revokes_each_membership_and_login_that_the_needs_no_longer_name() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let first = locked(&format!("{MEMBERSHIPS_AND_LOGINS} UNION ALL {PUBLIC}"));
    let at = sql
        .find(first.as_str())
        .unwrap_or_else(|| panic!("{first} is not in\n{sql}"));
    // The revocations come before the first create, so a statement that
    // fails later cannot leave stale access behind.
    assert!(at < first_create(&sql), "{sql}");
}

/// Returns the query that selects the pid of each session of [`spec`]'s
/// lost and unpaired roles, every session that holds or waits for a lock of
/// a role or database catalog row, every session whose role is not set
/// yet, and every session that holds its database's object lock but is
/// missing from `pg_stat_activity`, as a session still starting is before
/// PostgreSQL 18.
fn sessions() -> String {
    format!(
        "SELECT s.pid FROM pg_stat_activity s LEFT JOIN pg_roles r ON r.oid = s.usesysid WHERE s.backend_type = 'client backend' AND s.pid <> pg_backend_pid() AND (s.usesysid IS NULL OR NOT r.rolsuper AND (r.rolname IN (SELECT rolname FROM public.mxv_lost_roles) OR (r.rolname, s.datname) NOT IN {PAIRS} OR s.pid IN (SELECT l.pid FROM pg_locks l WHERE (l.locktype = 'transactionid' AND l.transactionid IN (SELECT xmax FROM pg_database UNION ALL SELECT xmax FROM pg_authid UNION ALL SELECT xmax FROM pg_auth_members)) OR (l.locktype = 'tuple' AND l.relation IN ('pg_database'::regclass, 'pg_authid'::regclass, 'pg_auth_members'::regclass))))) UNION SELECT l.pid FROM pg_locks l WHERE l.locktype = 'object' AND l.classid = 'pg_database'::regclass AND l.pid <> pg_backend_pid() AND l.pid NOT IN (SELECT a.pid FROM pg_stat_activity a WHERE a.pid IS NOT NULL)"
    )
}

/// The step that ends every session that [`sessions`] selects without
/// waiting for any, and then waits for them together for at most 5 seconds
/// in all, reading `pg_stat_activity` afresh each time, before it runs
/// `then`. The warning that PostgreSQL gives for a session that exited
/// before it was ended is left out of the log.
fn terminate(then: &str) -> String {
    format!(
        "DO $mxv$ DECLARE pids integer[]; remaining bigint; started timestamptz := clock_timestamp(); BEGIN PERFORM set_config('client_min_messages', 'error', true); pids := ARRAY({}); PERFORM pg_terminate_backend(pid) FROM unnest(pids) pid; PERFORM set_config('client_min_messages', 'warning', true); LOOP PERFORM pg_stat_clear_snapshot(); remaining := (SELECT count(*) FROM unnest(pids) pid WHERE pid IN (SELECT a.pid FROM pg_stat_activity a UNION SELECT l.pid FROM pg_locks l)); EXIT WHEN remaining = 0 OR clock_timestamp() >= started + interval '5000 milliseconds'; PERFORM pg_sleep(0.01); END LOOP;{then} END $mxv$;\n",
        sessions()
    )
}

/// What the last termination runs once it has waited: it empties the
/// table of lost roles only when every session it ended has exited, and
/// otherwise logs one warning naming how many have not.
const EMPTY_OR_WARN: &str = " IF remaining = 0 THEN DELETE FROM public.mxv_lost_roles; ELSE RAISE WARNING '% sessions that provisioning ended had not exited after 5000 milliseconds, so public.mxv_lost_roles keeps their roles and the next provisioning run ends their sessions again', remaining; END IF;";

/// Returns the start of the step that, on each try, builds the list of
/// statements that `statements` selects, reads the sessions afresh, lists
/// the sessions of [`sessions`], ends them without waiting and then runs
/// the statements, up to its first `EXECUTE`. PostgreSQL keeps one copy of
/// `pg_stat_activity` for a whole transaction, so without
/// `pg_stat_clear_snapshot` a later try would not see a session that
/// logged in after the first. Both lists are built before the first
/// session is ended, so no scan of the catalogs lies between the
/// termination and the first change. The warning that PostgreSQL gives
/// for a session that exited before it was ended is left out of the log.
fn locked(statements: &str) -> String {
    format!(
        "DO $mxv$ DECLARE statements text[]; statement text; tries integer := 0; BEGIN PERFORM set_config('lock_timeout', '500ms', true); LOOP tries := tries + 1; statements := ARRAY({statements}); PERFORM pg_stat_clear_snapshot(); PERFORM set_config('client_min_messages', 'error', true); PERFORM pg_terminate_backend(pid) FROM unnest(ARRAY({})) pid; PERFORM set_config('client_min_messages', 'warning', true); BEGIN FOREACH statement IN ARRAY statements LOOP EXECUTE statement;",
        sessions()
    )
}

/// The statement that revokes each grant a role passed on, as that role.
const PASSED_ON: &str = "SELECT format('GRANT %1$s ON DATABASE %2$I TO %3$I WITH GRANT OPTION; SET ROLE %3$I; REVOKE %1$s ON DATABASE %2$I FROM %4$s CASCADE; RESET ROLE%5$s', a.privilege_type, d.datname, g.rolname, CASE a.grantee WHEN 0 THEN 'PUBLIC' ELSE quote_ident(r.rolname) END, CASE WHEN EXISTS (SELECT FROM aclexplode(d.datacl) o WHERE o.grantee = a.grantor AND o.grantor = d.datdba AND o.privilege_type = a.privilege_type) THEN '' ELSE format('; REVOKE %s ON DATABASE %I FROM %I CASCADE', a.privilege_type, d.datname, g.rolname) END) FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles g ON g.oid = a.grantor LEFT JOIN pg_roles r ON r.oid = a.grantee WHERE a.privilege_type IN ('CONNECT', 'TEMPORARY') AND a.grantor <> d.datdba AND NOT g.rolsuper \\gexec";

/// Returns where each of `lines` is in `sql`, in order.
fn positions(sql: &str, lines: &[&str]) -> Vec<usize> {
    lines
        .iter()
        .map(|line| {
            sql.find(line)
                .unwrap_or_else(|| panic!("{line} is not in\n{sql}"))
        })
        .collect()
}

#[test]
fn the_sql_limits_how_long_a_statement_runs_or_waits_and_how_much_it_spills_before_it_revokes_anything()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let at = positions(
        &sql,
        &[
            "SET statement_timeout = '30s';",
            "SET lock_timeout = '5s';",
            "SET temp_file_limit = '64MB';",
        ],
    );
    let begin = sql.find("BEGIN;").unwrap();
    assert!(at.iter().all(|at| *at < begin), "{sql}");
    // No statement walks the grant graph, so a cycle in it cannot make
    // one run without end.
    assert!(!sql.contains("RECURSIVE"), "{sql}");
}

#[test]
fn the_sql_records_each_login_role_that_loses_a_membership_its_login_or_a_direct_grant_in_a_table_that_outlives_the_run()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let direct = format!(
        "INSERT INTO public.mxv_lost_roles SELECT r.rolname {BY_OWNER} AND (r.rolname, d.datname) NOT IN {PAIRS};"
    );
    let at = positions(
        &sql,
        &[
            "CREATE TABLE IF NOT EXISTS public.mxv_lost_roles (rolname name NOT NULL);",
            "BEGIN;",
            "INSERT INTO public.mxv_lost_roles SELECT m.rolname FROM pg_auth_members a JOIN pg_roles g ON g.oid = a.roleid JOIN pg_roles m ON m.oid = a.member WHERE left(g.rolname, 7) = 'mxv-db-' AND (m.rolname, g.rolname) NOT IN (VALUES ('mxv-task', 'mxv-db-audit'), ('mxv-task', 'mxv-db-db'), ('web', 'mxv-db-audit'), ('web', 'mxv-db-db'), ('worker', 'mxv-db-db'));",
            "INSERT INTO public.mxv_lost_roles SELECT rolname FROM pg_roles WHERE rolcanlogin AND NOT rolsuper AND left(rolname, 3) <> 'pg_' AND rolname NOT IN ('mxv-task', 'web', 'worker');",
            &direct,
        ],
    );
    assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{sql}");
    let first_revoke = sql.find("SELECT format('REVOKE").unwrap();
    assert!(at[4] < first_revoke, "{sql}");
    // The table is emptied only by the last termination, so a run that
    // dies before leaves the next run to end the sessions of its roles.
    let empty = sql.find("DELETE FROM public.mxv_lost_roles;").unwrap();
    assert!(sql.rfind("pg_terminate_backend").unwrap() < empty, "{sql}");
    assert!(empty < first_create(&sql), "{sql}");
    assert!(!sql.contains("TEMPORARY TABLE"), "{sql}");
}

#[test]
fn the_sql_revokes_each_passed_on_and_direct_grant_every_grant_option_and_public_inside_the_transaction_and_again_after_it()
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
    let commit = sql.find("COMMIT;").unwrap();
    // A grant that a role passed on goes before the grant option it used.
    assert!(
        sql.find(PASSED_ON).unwrap() < sql.find(option.as_str()).unwrap(),
        "{sql}"
    );
    for line in [PASSED_ON, by_owner.as_str(), option.as_str(), public] {
        let at: Vec<usize> = sql.match_indices(line).map(|(at, _)| at).collect();
        assert_eq!(at.len(), 2, "{line} is not in\n{sql} twice");
        assert!(at[0] < commit && commit < at[1], "{line} in\n{sql}");
        assert!(
            at[1] < first_create(&sql),
            "{line} comes after a create in\n{sql}"
        );
    }
    // Only grants that the owner made are selected for the owner's REVOKE.
    assert!(!sql.contains("rolsuper)"), "{sql}");
}

#[test]
fn the_sql_ends_the_sessions_and_makes_the_first_change_of_each_row_before_the_other_revocations_of_each_transaction_and_ends_them_after_each_commit()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let begins: Vec<usize> = sql.match_indices("BEGIN;\n").map(|(at, _)| at).collect();
    let commits: Vec<usize> = sql.match_indices("COMMIT;\n").map(|(at, _)| at).collect();
    assert_eq!((begins.len(), commits.len()), (2, 2), "{sql}");
    let first = sql
        .find(locked(&format!("{MEMBERSHIPS_AND_LOGINS} UNION ALL {PUBLIC}")).as_str())
        .unwrap_or_else(|| panic!("no first locked step in\n{sql}"));
    let second = sql
        .find(locked(PUBLIC).as_str())
        .unwrap_or_else(|| panic!("no second locked step in\n{sql}"));
    let passed_on: Vec<usize> = sql.match_indices(PASSED_ON).map(|(at, _)| at).collect();
    assert!(begins[0] < first && first < passed_on[0], "{sql}");
    assert!(passed_on[0] < commits[0], "{sql}");
    assert!(commits[0] < begins[1] && begins[1] < second, "{sql}");
    assert!(second < passed_on[1] && passed_on[1] < commits[1], "{sql}");
    // Each locked step ends the sessions, catches only a lock wait that
    // ran out and a row that another session changed and committed while
    // the step waited for it, and gives up after a bounded number of
    // tries. Any other internal error stops the run.
    assert_eq!(
        sql.matches("EXCEPTION WHEN lock_not_available OR internal_error THEN IF tries >= 20 OR (SQLSTATE = 'XX000' AND SQLERRM NOT IN ('tuple concurrently updated', 'tuple concurrently deleted')) THEN RAISE; END IF;")
            .count(),
        2,
        "{sql}"
    );
    // After each commit the run ends the sessions, all of them before it
    // waits for any.
    let ended = sql.find(terminate("").as_str()).unwrap();
    assert!(commits[0] < ended && ended < begins[1], "{sql}");
    let last = sql.find(terminate(EMPTY_OR_WARN).as_str()).unwrap();
    assert!(commits[1] < last && last < first_create(&sql), "{sql}");
    assert!(!sql.contains("pg_terminate_backend(s.pid, 5000)"), "{sql}");
}

#[test]
fn the_sql_empties_the_lost_role_table_only_when_every_ended_session_has_exited_and_otherwise_logs_how_many_have_not()
 {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let last = sql.find(terminate(EMPTY_OR_WARN).as_str()).unwrap();
    // The only statement that empties the table is the one inside the last
    // termination, after its count of the sessions still running.
    assert_eq!(
        sql.matches("DELETE FROM public.mxv_lost_roles").count(),
        1,
        "{sql}"
    );
    let empty = sql
        .find("IF remaining = 0 THEN DELETE FROM public.mxv_lost_roles;")
        .unwrap();
    let counted = sql[last..].find("remaining := (SELECT count(*)").unwrap() + last;
    assert!(last < counted && counted < empty, "{sql}");
    // Warnings are on again when the count is logged.
    let warnings_on = sql[last..]
        .find("PERFORM set_config('client_min_messages', 'warning', true); LOOP")
        .unwrap()
        + last;
    assert!(warnings_on < empty, "{sql}");
}

#[test]
fn the_sql_resolves_names_in_postgresql_s_own_schema_before_it_runs_any_query() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let path = sql
        .find("SET search_path = pg_catalog, pg_temp;\n")
        .unwrap_or_else(|| panic!("no search_path in\n{sql}"));
    assert!(path < sql.find("CREATE TABLE").unwrap(), "{sql}");
    assert!(path < sql.find("SELECT").unwrap(), "{sql}");
}

#[test]
fn the_sql_refuses_a_lost_role_table_that_another_role_owns_before_it_writes_to_it() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let sql = spec(Path::new("/bin/psql")).sql(&secret);
    let check = sql
        .find("DO $mxv$ BEGIN IF EXISTS (SELECT FROM pg_class WHERE oid = 'public.mxv_lost_roles'::regclass AND (relkind <> 'r' OR relowner <> (SELECT oid FROM pg_roles WHERE rolname = current_user))) THEN RAISE EXCEPTION")
        .unwrap_or_else(|| panic!("no owner check in\n{sql}"));
    assert!(
        sql.find("CREATE TABLE IF NOT EXISTS").unwrap() < check,
        "{sql}"
    );
    assert!(check < sql.find("INSERT INTO").unwrap(), "{sql}");
    assert!(check < sql.find("BEGIN;").unwrap(), "{sql}");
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
        format!(
            "mxv-admin 127.0.0.1 41002 postgres {}",
            password.expose_secret()
        )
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

/// Returns the first four lines of the superuser's session in `database`,
/// which undo what the app set there before any other statement runs.
fn entered(database: &str) -> [String; 4] {
    [
        format!("\\connect '{database}'"),
        "SET ROLE NONE;".to_owned(),
        "SET default_transaction_read_only = off;".to_owned(),
        "SET search_path = pg_catalog, pg_temp;".to_owned(),
    ]
}

/// Returns the spec of a merged manifest whose postgres service `api-db`
/// had the database `db` before the workspace gained its second checkout.
fn moved_spec() -> PostgresSpec {
    let mut manifest = Manifest::parse(
        "[service.api-db]\nkind = \"postgres\"\n\n[processes.api-web]\nargv = [\"web\"]\nneeds = [\"api-db\"]\n",
        Path::new("/workspace/mxv.toml"),
    )
    .unwrap();
    manifest
        .former_databases
        .renamed
        .insert("api-db".to_owned(), "db".to_owned());
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    PostgresSpec::of(&manifest, &ports, Path::new("/bin/psql")).unwrap()
}

/// The statement that renames `db` to `api-db` while `db` exists and
/// `api-db` does not.
const RENAME: &str = "SELECT 'ALTER DATABASE \"db\" RENAME TO \"api-db\"' WHERE EXISTS (SELECT FROM pg_database WHERE datname = 'db') AND NOT EXISTS (SELECT FROM pg_database WHERE datname = 'api-db') \\gexec";

#[test]
fn the_sql_renames_the_former_database_before_it_creates_any() {
    let spec = moved_spec();
    assert_eq!(
        spec.renamed,
        BTreeMap::from([("api-db".to_owned(), "db".to_owned())])
    );
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    let rename = sql
        .find(RENAME)
        .unwrap_or_else(|| panic!("no rename in\n{sql}"));
    // The revocation has ended every session in `db` first.
    let revoked = sql.rfind("DELETE FROM public.mxv_lost_roles").unwrap();
    let created = sql.find("CREATE DATABASE").unwrap();
    assert!(revoked < rename && rename < created, "{sql}");
}

#[test]
fn the_sql_gives_the_former_groups_objects_to_the_new_group_inside_the_renamed_database() {
    let sql = moved_spec().sql(&ServiceSecret::from_bytes([5; 32]));
    let check = "SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mxv-db-db') AND NOT EXISTS (SELECT FROM pg_database WHERE datname = 'db') AS mxv_moved \\gset";
    let lines: Vec<&str> = sql.lines().collect();
    let at = lines
        .iter()
        .position(|line| *line == check)
        .unwrap_or_else(|| panic!("no check in\n{sql}"));
    assert_eq!(lines[at + 1], "\\if :mxv_moved");
    assert_eq!(lines[at + 2..at + 6], entered("api-db"));
    let reassign = lines[at..]
        .iter()
        .position(|line| *line == "REASSIGN OWNED BY \"mxv-db-db\" TO \"mxv-db-api-db\";")
        .unwrap();
    // The new session leaves statement text out of the server's log too.
    assert!(lines[at + 2..at + reassign].contains(&"SET log_min_error_statement = panic;"));
    assert!(lines[at + reassign..].contains(&"\\endif"));
    // The group of `api-db` exists and owns it before its objects move.
    assert!(sql.find(&retried("api-db")).unwrap() < sql.find(check).unwrap());
}

#[test]
fn the_sql_gives_the_former_groups_default_privileges_to_the_new_group_and_then_drops_the_former_groups_own()
 {
    let sql = moved_spec().sql(&ServiceSecret::from_bytes([5; 32]));
    let lines: Vec<&str> = sql.lines().collect();
    let reassign = lines
        .iter()
        .position(|line| *line == "REASSIGN OWNED BY \"mxv-db-db\" TO \"mxv-db-api-db\";")
        .unwrap_or_else(|| panic!("no reassign in\n{sql}"));
    let copy = lines
        .iter()
        .position(|line| line.contains("FROM pg_default_acl"))
        .unwrap_or_else(|| panic!("no copy of the default privileges in\n{sql}"));
    let dropped = lines
        .iter()
        .position(|line| *line == "DROP OWNED BY \"mxv-db-db\";")
        .unwrap_or_else(|| panic!("no drop of the former group's privileges in\n{sql}"));
    let end = lines[reassign..]
        .iter()
        .position(|line| *line == "\\endif")
        .unwrap()
        + reassign;
    assert!(reassign < copy && copy < dropped && dropped < end, "{sql}");
    let copy = lines[copy];
    // A global entry replaces the built-in defaults, so it is revoked
    // before its grants; an entry for a schema only adds grants.
    assert!(
        copy.contains("FOR ROLE %I REVOKE ALL ON %s FROM PUBLIC, %I', 'mxv-db-api-db', "),
        "{copy}"
    );
    assert!(copy.contains("GRANT %s ON %s TO %s%s"), "{copy}");
    assert!(copy.contains("' IN SCHEMA ' || "), "{copy}");
    assert!(copy.contains("WHERE rolname = 'mxv-db-db'"), "{copy}");
    assert!(copy.ends_with("ORDER BY oid, step \\gexec"), "{copy}");
}

#[test]
fn a_spec_without_a_former_name_renames_nothing() {
    let spec = spec(Path::new("/bin/psql"));
    assert!(spec.renamed.is_empty());
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    assert!(!sql.contains("RENAME TO"), "{sql}");
    assert!(!sql.contains("REASSIGN"), "{sql}");
    assert!(!sql.contains("pg_default_acl"), "{sql}");
    assert!(!sql.contains("DROP OWNED"), "{sql}");
}

#[test]
fn a_former_name_that_a_service_still_uses_is_not_renamed() {
    let mut manifest = Manifest::parse(
        "[service.db]\nkind = \"postgres\"\n\n[service.api-db]\nkind = \"postgres\"\n",
        Path::new("/workspace/mxv.toml"),
    )
    .unwrap();
    manifest
        .former_databases
        .renamed
        .insert("api-db".to_owned(), "db".to_owned());
    let spec = PostgresSpec::of(&manifest, &BTreeMap::new(), Path::new("/bin/psql")).unwrap();
    assert!(spec.renamed.is_empty());
}

/// Returns the former databases of the workspace `shop`: `db`, whose
/// service the checkouts `api` and `web` both declare, and `store`, which the checkout
/// `admin` alone had before it was named `admin-store`.
fn former() -> crate::manifest::FormerDatabases {
    let mut former = crate::manifest::FormerDatabases::default();
    former.shared.insert(
        "db".to_owned(),
        crate::manifest::SharedDatabase {
            checkouts: vec!["api".to_owned(), "web".to_owned()],
            databases: vec!["api-db".to_owned(), "web-db".to_owned()],
        },
    );
    former
        .renamed
        .insert("admin-store".to_owned(), "store".to_owned());
    former
}

#[test]
fn a_database_whose_service_two_checkouts_declare_is_named_in_a_warning_only_while_it_exists() {
    let shop = "shop".parse().unwrap();
    assert_eq!(
        super::rename::warnings(&former(), &BTreeSet::new(), &shop),
        Vec::<String>::new()
    );
    assert_eq!(
        super::rename::warnings(&former(), &set(&["db"]), &shop),
        [
            "the checkouts api and web both declare the postgres service `db`, so mxv cannot tell which of them the database `db` belongs to. Each now has its own database, `api-db` and `web-db`, which start empty. The database `db` keeps its data and no process uses it; `mxv remove shop` deletes it with the workspace"
        ]
    );
}

#[test]
fn a_former_database_left_beside_its_new_name_is_named_in_a_warning() {
    let shop = "shop".parse().unwrap();
    assert_eq!(
        super::rename::warnings(&former(), &set(&["store"]), &shop),
        [
            "the database `store` still exists beside `admin-store`, which took its place as the database of a checkout's postgres service, so mxv did not rename it and `admin-store` holds none of its data. The database `store` keeps its data and no process uses it; `mxv remove shop` deletes it with the workspace"
        ]
    );
}

/// Returns the spec of [`MANIFEST`] whose service `audit` names pgvector.
fn vector_spec() -> PostgresSpec {
    let text = MANIFEST.replace(
        "[service.audit]\nkind = \"postgres\"\n",
        "[service.audit]\nkind = \"postgres\"\nextensions = [\"vector\"]\n",
    );
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    PostgresSpec::of(&manifest, &ports, Path::new("/bin/psql")).unwrap()
}

#[test]
fn a_spec_names_the_extensions_of_each_database_whose_service_declares_one() {
    let vector = || BTreeSet::from([Extension::Vector]);
    assert_eq!(
        vector_spec().extensions,
        BTreeMap::from([("audit".to_owned(), vector())])
    );
}

#[test]
fn a_checkouts_extensions_follow_its_prefixed_database() {
    let text = "[service.db]\nkind = \"postgres\"\nextensions = [\"vector\"]\n";
    let plain = "[service.db]\nkind = \"postgres\"\n";
    let mut manifests = [("api", text), ("web", plain)].map(|(prefix, text)| {
        Manifest::parse(text, Path::new("/repo/mxv.toml"))
            .unwrap()
            .services_renamed(&|name| format!("{prefix}-{name}"))
    });
    let web = std::mem::take(&mut manifests[1].services);
    manifests[0].services.extend(web);
    let spec = PostgresSpec::of(&manifests[0], &BTreeMap::new(), Path::new("/bin/psql")).unwrap();
    assert_eq!(spec.databases, set(&["api-db", "web-db"]));
    assert_eq!(
        spec.extensions,
        BTreeMap::from([("api-db".to_owned(), BTreeSet::from([Extension::Vector]))])
    );
}

#[test]
fn the_sql_creates_each_extension_last_and_after_set_role_none() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let mut spec = vector_spec();
    // The rename's own session in the database comes first.
    spec.renamed = BTreeMap::from([("audit".to_owned(), "old".to_owned())]);
    let sql = spec.sql(&secret);
    let last = [
        "\\endif",
        "\\connect 'audit'",
        "SET ROLE NONE;",
        "SET default_transaction_read_only = off;",
        "SET search_path = pg_catalog, pg_temp;",
        "SET log_min_error_statement = panic;",
        "\\set VERBOSITY terse",
        "SET client_min_messages = warning;",
        "SET search_path = pg_catalog, pg_temp;",
        "SET statement_timeout = '30s';",
        "SET lock_timeout = '5s';",
        "SET temp_file_limit = '64MB';",
        "CREATE EXTENSION IF NOT EXISTS \"vector\" SCHEMA \"public\";\n",
    ]
    .join("\n");
    assert!(sql.ends_with(&last), "{sql}");
    assert_eq!(sql.matches("CREATE EXTENSION").count(), 1, "{sql}");
}

#[test]
fn the_sql_of_a_removed_extension_drops_nothing() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let (named, removed) = (vector_spec(), spec(Path::new("/bin/psql")));
    let (with, without) = (named.sql(&secret), removed.sql(&secret));
    assert!(!without.contains("EXTENSION"), "{without}");
    // The run with the name adds one session, which only creates.
    let session = with.strip_prefix(&without).unwrap();
    for word in ["DROP", "ALTER", "UPDATE", "CASCADE", "VERSION"] {
        assert!(!session.contains(word), "{word} is in\n{session}");
    }
}

#[test]
fn a_provision_argument_without_extensions_is_unchanged() {
    let value = serde_json::to_value(spec(Path::new("/bin/psql"))).unwrap();
    let keys: BTreeSet<String> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        set(&["databases", "logins", "port", "psql", "renamed"])
    );
    let read: PostgresSpec = serde_json::from_value(value).unwrap();
    assert!(read.extensions.is_empty());

    let named = serde_json::to_value(vector_spec()).unwrap();
    assert_eq!(
        named["extensions"],
        serde_json::json!({ "audit": ["vector"] })
    );
    let read: PostgresSpec = serde_json::from_value(named.clone()).unwrap();
    assert_eq!(read, vector_spec());
    // An argument cannot carry a name that is off the list into the SQL.
    let mut other = named;
    other["extensions"]["audit"][0] = "plpython3u".into();
    assert!(serde_json::from_value::<PostgresSpec>(other).is_err());
}

/// Returns the spec of [`MANIFEST`] whose service `audit` names a collation.
fn sorted_spec() -> PostgresSpec {
    let text = MANIFEST.replace(
        "[service.audit]\nkind = \"postgres\"\n",
        "[service.audit]\nkind = \"postgres\"\ncollation = \"en_US.UTF-8\"\n",
    );
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    PostgresSpec::of(&manifest, &ports, Path::new("/bin/psql")).unwrap()
}

/// The end of the statement that creates a database with the collation, as
/// it stands inside the text of a `\gexec` query.
const ORDER: &str =
    " LOCALE_PROVIDER icu ICU_LOCALE ''en-US-u-ka-shifted-kv-symbol'' TEMPLATE template0";

/// The statement that fails on a PostgreSQL without ICU.
const TRY_ICU: &str = "DO $mxv$ BEGIN CREATE COLLATION pg_temp.mxv_icu (provider = icu, locale = 'en-US-u-ka-shifted-kv-symbol'); DROP COLLATION pg_temp.mxv_icu; EXCEPTION WHEN feature_not_supported THEN RAISE EXCEPTION 'the manifest names a `collation`, and this PostgreSQL was built without ICU, which mxv needs for it; put a PostgreSQL with ICU on PATH, such as the one of Homebrew or Postgres.app, or remove `collation`, and run up again'; END $mxv$;\n";

#[test]
fn a_checkouts_collation_follows_its_prefixed_database() {
    let text = "[service.db]\nkind = \"postgres\"\ncollation = \"en_US.UTF-8\"\n";
    let plain = "[service.db]\nkind = \"postgres\"\n";
    let mut manifests = [("api", text), ("web", plain)].map(|(prefix, text)| {
        Manifest::parse(text, Path::new("/repo/mxv.toml"))
            .unwrap()
            .services_renamed(&|name| format!("{prefix}-{name}"))
    });
    let web = std::mem::take(&mut manifests[1].services);
    manifests[0].services.extend(web);
    let spec = PostgresSpec::of(&manifests[0], &BTreeMap::new(), Path::new("/bin/psql")).unwrap();
    assert_eq!(spec.databases, set(&["api-db", "web-db"]));
    assert_eq!(
        spec.collations,
        BTreeMap::from([("api-db".to_owned(), Collation::EnUsUtf8)])
    );
}

#[test]
fn the_sql_creates_only_the_named_database_with_icu_from_template0() {
    let sql = sorted_spec().sql(&ServiceSecret::from_bytes([5; 32]));
    for (database, order) in [("audit", ORDER), ("db", "")] {
        let line = format!(
            "SELECT 'CREATE DATABASE \"{database}\" OWNER \"mxv-db-{database}\" ALLOW_CONNECTIONS false{order}' WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = '{database}') \\gexec"
        );
        assert!(
            sql.lines().any(|got| got == line),
            "{line} is not in\n{sql}"
        );
    }
    assert_eq!(sql.matches("template0").count(), 1, "{sql}");
}

#[test]
fn the_sql_tries_icu_before_it_revokes_anything() {
    let mut spec = sorted_spec();
    let both = ["audit", "db"].map(|name| (name.to_owned(), Collation::EnUsUtf8));
    spec.collations = BTreeMap::from(both);
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    // One rule is tried once, whichever number of databases names it, and
    // nothing but the session's settings comes before it.
    assert_eq!(sql.matches(TRY_ICU).count(), 1, "{sql}");
    let (before, _) = sql.split_once(TRY_ICU).unwrap();
    assert!(
        before
            .lines()
            .all(|line| line.starts_with("SET ") || line.starts_with("\\set ")),
        "{before}"
    );
}

#[test]
fn a_provision_argument_and_sql_without_collation_are_unchanged() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    let plain = spec(Path::new("/bin/psql"));
    let value = serde_json::to_value(&plain).unwrap();
    let keys: BTreeSet<String> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        set(&["databases", "logins", "port", "psql", "renamed"])
    );
    let read: PostgresSpec = serde_json::from_value(value).unwrap();
    assert_eq!(read, plain);
    let sql = plain.sql(&secret);
    for word in ["COLLATION", "LOCALE", "icu", "template0"] {
        assert!(!sql.contains(word), "{word} is in\n{sql}");
    }
    // The key adds these two texts and changes nothing else.
    let named = sorted_spec().sql(&secret);
    assert_eq!(named.replace(TRY_ICU, "").replace(ORDER, ""), sql);
}

#[test]
fn a_provision_argument_names_each_collation_and_takes_no_name_off_the_list() {
    let named = serde_json::to_value(sorted_spec()).unwrap();
    assert_eq!(
        named["collations"],
        serde_json::json!({ "audit": "en_US.UTF-8" })
    );
    let read: PostgresSpec = serde_json::from_value(named.clone()).unwrap();
    assert_eq!(read, sorted_spec());
    let mut other = named;
    other["collations"]["audit"] = "C' TEMPLATE x; --".into();
    assert!(serde_json::from_value::<PostgresSpec>(other).is_err());
}

#[test]
fn a_manifest_without_collation_asks_the_cluster_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = psql(dir.path(), 0);
    let secret = ServiceSecret::from_bytes([5; 32]);
    let ask =
        |spec: &PostgresSpec| super::in_another_order(&path, 41_002, &secret, &spec.collations);
    assert_eq!(ask(&spec(&path)), BTreeSet::new());
    assert!(!dir.path().join("args").exists());
}

#[test]
fn a_collation_asks_the_cluster_once_which_databases_have_another_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = psql(dir.path(), 0);
    let secret = ServiceSecret::from_bytes([5; 32]);
    super::in_another_order(&path, 41_002, &secret, &sorted_spec().collations);
    let args = fs::read_to_string(dir.path().join("args")).unwrap();
    assert_eq!(
        args.trim(),
        "-X -q -tA -v ON_ERROR_STOP=1 -c SELECT datname FROM pg_database d WHERE datname IN ('audit') AND (d.datlocprovider <> 'i' OR coalesce(to_jsonb(d)->>'datlocale', to_jsonb(d)->>'daticulocale') IS DISTINCT FROM 'en-US-u-ka-shifted-kv-symbol')"
    );
}

#[test]
fn a_database_in_another_order_than_its_service_names_is_named_in_a_warning() {
    let collations = sorted_spec().collations;
    let cluster = Path::new("/data/services/x/postgres");
    assert_eq!(
        super::order_warnings(&collations, &BTreeSet::new(), &BTreeSet::new(), cluster),
        Vec::<String>::new()
    );
    assert_eq!(
        super::order_warnings(&collations, &set(&["audit"]), &set(&["db"]), cluster),
        [
            "the database `audit` was made without the order that its service names, `collation = \"en_US.UTF-8\"`, and PostgreSQL cannot change the order of an existing database, so `audit` keeps its data and its old order. To get the new order, save what you need with `pg_dump`, run `mxv down`, move the directory \"/data/services/x/postgres\" away and run `mxv up`, which makes an empty cluster. That directory holds every postgres database of this workspace"
        ]
    );
}

#[test]
fn the_order_warning_of_a_createdb_service_also_names_the_statement_that_creates_the_database() {
    let warnings = super::order_warnings(
        &sorted_spec().collations,
        &set(&["audit"]),
        &set(&["audit"]),
        Path::new("/data/services/x/postgres"),
    );
    let [warning] = warnings.as_slice() else {
        panic!("{warnings:?}");
    };
    let order = ORDER.replace("''", "'");
    assert!(
        warning.ends_with(&format!(
            " holds every postgres database of this workspace. A process or task of the service can also drop the database over `postgres` and create it with `CREATE DATABASE \"audit\"{order};`, and the `mxv up` after that repairs it"
        )),
        "{warning}"
    );
}

/// The clauses that select each login of `db` in [`MANIFEST`] that lacks its
/// role setting there.
const UNSET: &str = "FROM (VALUES ('mxv-task', 'db', 'role=mxv-db-db'), ('web', 'db', 'role=mxv-db-db'), ('worker', 'db', 'role=mxv-db-db')) n (login, database, setting) JOIN pg_database d ON d.datname = n.database JOIN pg_roles r ON r.rolname = n.login WHERE NOT EXISTS (SELECT FROM pg_db_role_setting s WHERE s.setdatabase = d.oid AND s.setrole = r.oid AND n.setting = ANY (s.setconfig))";

#[test]
fn the_sql_repairs_a_createdb_database_after_the_roles_are_set_and_before_the_extensions() {
    let mut spec = createdb_spec(&["db"]);
    spec.extensions = BTreeMap::from([("db".to_owned(), BTreeSet::from([Extension::Vector]))]);
    let sql = spec.sql(&ServiceSecret::from_bytes([5; 32]));
    let entered = format!("\\if :mxv_owned_0\n{}\n", entered("db").join("\n"));
    let at = positions(
        &sql,
        &[
            // The logins that lack a setting are noted before any is set.
            &format!(
                "CREATE TEMPORARY TABLE pg_temp.mxv_unset AS SELECT r.rolname, d.datname {UNSET};"
            ),
            "ALTER ROLE \"worker\" IN DATABASE \"db\" SET role = 'mxv-db-db';",
            "ARRAY(SELECT a.pid FROM pg_stat_activity a JOIN pg_temp.mxv_unset u ON u.rolname = a.usename AND u.datname = a.datname WHERE a.backend_type = 'client backend')",
            "SELECT EXISTS (SELECT FROM pg_shdepend s JOIN pg_database d ON d.oid = s.dbid JOIN pg_roles r ON r.oid = s.refobjid WHERE s.refclassid = 'pg_authid'::regclass AND s.deptype = 'o' AND d.datname = 'db' AND r.rolname IN ('mxv-task', 'web', 'worker')) AS mxv_owned_0 \\gset",
            &entered,
            "REASSIGN OWNED BY \"mxv-task\", \"web\", \"worker\" TO \"mxv-db-db\";\n\\endif\n",
            "CREATE EXTENSION",
        ],
    );
    assert!(at.is_sorted(), "{sql}");
    assert_eq!(sql.matches("REASSIGN").count(), 1, "{sql}");
}

#[test]
fn the_sql_repairs_each_createdb_database_for_its_own_logins_after_every_check() {
    let sql = createdb_spec(&["db", "audit"]).sql(&ServiceSecret::from_bytes([5; 32]));
    let at = positions(
        &sql,
        &[
            "d.datname = 'audit' AND r.rolname IN ('mxv-task', 'web')) AS mxv_owned_0 \\gset",
            "d.datname = 'db' AND r.rolname IN ('mxv-task', 'web', 'worker')) AS mxv_owned_1 \\gset",
            "\\if :mxv_owned_0\n\\connect 'audit'\n",
            "REASSIGN OWNED BY \"mxv-task\", \"web\" TO \"mxv-db-audit\";",
            "\\if :mxv_owned_1\n\\connect 'db'\n",
            "REASSIGN OWNED BY \"mxv-task\", \"web\", \"worker\" TO \"mxv-db-db\";",
        ],
    );
    assert!(at.is_sorted(), "{sql}");
}

#[test]
fn the_sql_without_createdb_notes_no_login_and_gives_no_table_away() {
    let sql = spec(Path::new("/bin/psql")).sql(&ServiceSecret::from_bytes([5; 32]));
    for word in ["mxv_unset", "mxv_owned", "REASSIGN", "\\connect"] {
        assert!(!sql.contains(word), "{word} is in\n{sql}");
    }
}

#[test]
fn a_manifest_without_createdb_asks_the_cluster_for_no_recreated_database() {
    let dir = tempfile::tempdir().unwrap();
    let spec = spec(&psql(dir.path(), 0));
    let secret = ServiceSecret::from_bytes([5; 32]);
    assert_eq!(super::recreated(&spec, &secret), BTreeSet::new());
    assert!(!dir.path().join("args").exists());
}

/// Returns [`createdb_spec`] of `db` with a fake `psql` in `dir` that runs
/// `script`.
fn asked_by(dir: &Path, script: &str) -> PostgresSpec {
    let path = dir.join("psql");
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mut spec = createdb_spec(&["db"]);
    spec.psql = path;
    spec
}

#[test]
fn a_createdb_service_asks_the_cluster_once_which_databases_lack_a_role_setting() {
    let dir = tempfile::tempdir().unwrap();
    let args = dir.path().join("args");
    let script = format!("echo \"$*\" >> '{}'\necho db", args.display());
    let spec = asked_by(dir.path(), &script);
    let secret = ServiceSecret::from_bytes([5; 32]);
    assert_eq!(super::recreated(&spec, &secret), set(&["db"]));
    assert_eq!(
        fs::read_to_string(args).unwrap().trim(),
        format!("-X -q -tA -v ON_ERROR_STOP=1 -c SELECT DISTINCT d.datname {UNSET}")
    );
}

#[test]
fn a_server_that_refuses_or_does_not_answer_gives_no_sign_within_a_few_seconds() {
    let secret = ServiceSecret::from_bytes([5; 32]);
    for script in ["echo db\nexit 2", "echo db\nexec sleep 60"] {
        let dir = tempfile::tempdir().unwrap();
        let spec = asked_by(dir.path(), script);
        let began = Instant::now();
        assert_eq!(super::recreated(&spec, &secret), BTreeSet::new());
        assert!(began.elapsed() < Duration::from_secs(8), "{script}");
    }
}
