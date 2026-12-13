#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that a fake client writes, and the real clock"
)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{MysqlSpec, drops, locks, provision};
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::manifest::Manifest;

const SECRET: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// A manifest with the mysql services `db` and `api_db` and the processes
/// `web`, which needs `db`, `worker`, which needs `api_db`, and `cron`,
/// which needs nothing.
const MANIFEST: &str = r#"
[service.db]
kind = "mysql"
env = { DATABASE_URL = "{url}" }

[service.api_db]
kind = "mysql"
env = { API_URL = "{url}" }

[processes.web]
argv = ["web"]
needs = ["db"]

[processes.worker]
argv = ["worker"]
needs = ["api_db"]

[processes.cron]
argv = ["cron"]
"#;

fn spec(prefix: Option<&str>, data: Option<&ServiceData>) -> MysqlSpec {
    let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    manifest.mysql_prefix = prefix.map(str::to_owned);
    MysqlSpec::of(&manifest, Path::new("/bin/mysql"), data).unwrap()
}

fn rows(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| row.iter().map(|cell| (*cell).to_owned()).collect())
        .collect()
}

#[test]
fn a_manifest_without_a_mysql_service_has_no_spec() {
    let manifest = Manifest::parse(
        "[processes.web]\nargv = [\"web\"]\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    assert_eq!(
        MysqlSpec::of(&manifest, Path::new("/bin/mysql"), None),
        None
    );
}

#[test]
fn each_need_gets_an_account_for_its_database_alone_and_each_database_a_task_account() {
    let spec = spec(Some("app"), None);
    assert_eq!(
        spec.databases,
        BTreeSet::from(["app-api_db".to_owned(), "app-db".to_owned()])
    );
    let accounts: Vec<(&str, &str)> = spec
        .accounts
        .iter()
        .map(|(account, database)| (account.as_str(), database.as_str()))
        .collect();
    assert_eq!(
        accounts,
        [
            ("app-web.app-db", "app-db"),
            ("app-worker.app-api_db", "app-api_db"),
            ("mxv-task.app-api_db", "app-api_db"),
            ("mxv-task.app-db", "app-db"),
        ]
    );
}

#[test]
fn a_manifest_without_a_prefix_names_its_databases_after_its_services() {
    let spec = spec(None, None);
    assert_eq!(
        spec.databases,
        BTreeSet::from(["api_db".to_owned(), "db".to_owned()])
    );
    assert!(spec.accounts.contains_key("web.db"), "{:?}", spec.accounts);
}

#[test]
fn every_call_names_the_option_file_first_then_the_host_and_the_socket() {
    let data = ServiceData::at("/data/services/1".into());
    let spec = spec(Some("app"), Some(&data));
    assert_eq!(
        spec.words(),
        [
            "/bin/mysql",
            "--defaults-file=/data/services/1/mysql.run/client.cnf",
            "--host=localhost",
            "--socket=/data/services/1/mysql.run/mysqld.sock",
            "--protocol=SOCKET",
            "--connect-timeout=10",
            "--batch",
            "--skip-column-names",
        ]
    );
}

#[test]
fn stale_keeps_the_admin_mysqls_own_accounts_and_the_named_ones() {
    let spec = spec(Some("app"), None);
    let listed = rows(&[
        &["mxv-admin", "localhost"],
        &["mysql.sys", "localhost"],
        &["mysql.session", "localhost"],
        &["mysql.infoschema", "localhost"],
        &["app-web.app-db", "127.0.0.1"],
        &["app-web.app-db", "%"],
        &["app-gone.app-db", "127.0.0.1"],
        &["mxv-admin", "127.0.0.1"],
        &["root", "localhost"],
    ]);
    assert_eq!(
        spec.stale(&listed),
        [
            ("app-web.app-db".to_owned(), "%".to_owned()),
            ("app-gone.app-db".to_owned(), "127.0.0.1".to_owned()),
            ("mxv-admin".to_owned(), "127.0.0.1".to_owned()),
            ("root".to_owned(), "localhost".to_owned()),
        ]
    );
}

#[test]
fn kills_end_the_sessions_of_unnamed_accounts_and_of_logins_in_progress() {
    let spec = spec(Some("app"), None);
    let listed = rows(&[
        &["11", "mxv-admin"],
        &["12", "app-web.app-db"],
        &["13", "app-gone.app-db"],
        &["14", ""],
        &["15", "event_scheduler"],
        &["1; DROP DATABASE x", "intruder"],
    ]);
    assert_eq!(
        spec.kills(&listed),
        "KILL CONNECTION 13;\nKILL CONNECTION 14;\nKILL CONNECTION 15;\n"
    );
}

#[test]
fn locks_and_drops_quote_each_account_and_keep_a_definer() {
    let stale = [
        ("app-gone.app-db".to_owned(), "127.0.0.1".to_owned()),
        ("it's".to_owned(), "%".to_owned()),
    ];
    assert_eq!(
        locks(&stale),
        "ALTER USER IF EXISTS 'app-gone.app-db'@'127.0.0.1' ACCOUNT LOCK;\nALTER USER IF EXISTS 'it''s'@'%' ACCOUNT LOCK;\n"
    );
    let definers = BTreeSet::from(["app-gone.app-db@127.0.0.1".to_owned()]);
    assert_eq!(
        drops(&stale, &definers),
        "DROP USER IF EXISTS 'it''s'@'%';\n"
    );
}

#[test]
fn creates_makes_each_database_and_grants_each_account_its_database_alone() {
    let spec = spec(Some("app"), None);
    let secret = ServiceSecret::from_hex(SECRET).unwrap();
    let sql = spec.creates(&secret);
    let web = secret.password("app-web.app-db");
    assert!(sql.starts_with(
        "CREATE DATABASE IF NOT EXISTS `app-api_db`;\nCREATE DATABASE IF NOT EXISTS `app-db`;\n"
    ));
    assert!(
        sql.contains(&format!(
            "CREATE USER IF NOT EXISTS 'app-web.app-db'@'127.0.0.1' IDENTIFIED BY '{}';\nALTER USER 'app-web.app-db'@'127.0.0.1' IDENTIFIED BY '{}' ACCOUNT UNLOCK;\nGRANT ALL ON `app-db`.* TO 'app-web.app-db'@'127.0.0.1';\n",
            web.reveal(),
            web.reveal()
        )),
        "{sql}"
    );
    // The underscore of `app-api_db` is a wildcard in a grant, so the grant
    // escapes it and covers that database alone.
    assert!(
        sql.contains("GRANT ALL ON `app-api\\_db`.* TO 'app-worker.app-api_db'@'127.0.0.1';"),
        "{sql}"
    );
    assert!(!sql.contains("DROP DATABASE"), "{sql}");
}

/// Writes a fake `mysql` into `dir` that appends its arguments, the
/// variables that could redirect it, and its standard input to `calls`,
/// and prints nothing.
fn fake_client(dir: &Path) -> std::path::PathBuf {
    let client = dir.join("mysql");
    let calls = dir.join("calls");
    std::fs::write(
        &client,
        format!(
            "#!/bin/sh\n{{ echo \"args $*\"; echo \"login ${{MYSQL_TEST_LOGIN_FILE-unset}}\"; echo \"host ${{MYSQL_HOST-unset}} ${{MYSQL_TCP_PORT-unset}} ${{MYSQL_UNIX_PORT-unset}} ${{MYSQL_PWD-unset}} ${{MXV_SERVICES_SECRET-unset}}\"; cat; echo; }} >> {}\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
    client
}

#[test]
fn every_mysql_call_passes_host_and_socket_and_a_missing_login_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = ServiceData::at(dir.path().join("services"));
    std::fs::create_dir_all(data.mysql_run()).unwrap();
    let client = fake_client(dir.path());
    let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    manifest.mysql_prefix = Some("app".to_owned());
    let spec = MysqlSpec::of(&manifest, &client, Some(&data)).unwrap();
    let secret = ServiceSecret::from_hex(SECRET).unwrap();
    let mut logged = Vec::new();
    provision(
        &spec,
        Some(&secret),
        Instant::now() + Duration::from_secs(30),
        &mut |line| logged.push(line.to_owned()),
    )
    .unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    let login = data.mysql_run().join("no-login-file");
    let words = spec.words()[1..].join(" ");
    let mut count = 0;
    for line in calls.lines() {
        if let Some(args) = line.strip_prefix("args ") {
            count += 1;
            assert_eq!(args, words);
        } else if let Some(file) = line.strip_prefix("login ") {
            assert_eq!(Path::new(file), login);
        } else if let Some(variables) = line.strip_prefix("host ") {
            assert_eq!(variables, "unset unset unset unset unset");
        }
    }
    // The accounts, the sessions and the creates.
    assert_eq!(count, 3, "{calls}");
    assert!(!login.exists());
    assert!(!data.mysql_run().join("client.cnf").exists());
    assert!(
        !calls.contains(secret.password("mxv-admin").reveal()),
        "{calls}"
    );
    assert_eq!(
        logged,
        ["mysql databases app-api_db, app-db and their accounts exist"]
    );
}

#[test]
fn provision_without_a_secret_refuses() {
    let spec = spec(Some("app"), None);
    let error = provision(&spec, None, Instant::now(), &mut |_| {}).unwrap_err();
    assert!(matches!(error, super::ProvisionError::NoSecret), "{error}");
}

/// Writes a fake `mysql` into `dir` that appends its standard input to
/// `calls`, lists the account `app-gone.app-db`@`127.0.0.1` when asked for
/// the accounts, and exits with `code` when its input holds `fail_on`.
fn scripted_client(dir: &Path, fail_on: &str, code: i32) -> std::path::PathBuf {
    let client = dir.join("mysql");
    let calls = dir.join("calls");
    std::fs::write(
        &client,
        format!(
            "#!/bin/sh\ninput=$(cat)\nprintf '%s\\n--\\n' \"$input\" >> {calls}\ncase \"$input\" in *'{fail_on}'*) exit {code};; esac\ncase \"$input\" in *'FROM mysql.user'*) printf 'app-gone.app-db\\t127.0.0.1\\n';; esac\nexit 0\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
    client
}

fn run_scripted(
    fail_on: &str,
    code: i32,
) -> (tempfile::TempDir, Result<(), super::ProvisionError>) {
    let dir = tempfile::tempdir().unwrap();
    let result = run_scripted_in(dir.path(), fail_on, code);
    (dir, result)
}

/// Runs the provisioning with [`scripted_client`] in `dir`, which keeps the
/// calls of earlier runs in `dir`.
fn run_scripted_in(dir: &Path, fail_on: &str, code: i32) -> Result<(), super::ProvisionError> {
    let data = ServiceData::at(dir.join("services"));
    std::fs::create_dir_all(data.mysql_run()).unwrap();
    let client = scripted_client(dir, fail_on, code);
    let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    manifest.mysql_prefix = Some("app".to_owned());
    let spec = MysqlSpec::of(&manifest, &client, Some(&data)).unwrap();
    let secret = ServiceSecret::from_hex(SECRET).unwrap();
    let result = provision(
        &spec,
        Some(&secret),
        Instant::now() + Duration::from_secs(30),
        &mut |_| {},
    );
    assert!(!data.mysql_run().join("client.cnf").exists());
    result
}

#[test]
fn every_lock_kill_and_drop_comes_before_the_first_create() {
    let (dir, result) = run_scripted("never", 0);
    result.unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    let at = |text: &str| {
        calls
            .find(text)
            .unwrap_or_else(|| panic!("no {text} in {calls}"))
    };
    let lock = at("ALTER USER IF EXISTS 'app-gone.app-db'@'127.0.0.1' ACCOUNT LOCK;");
    let definers = at("information_schema.TRIGGERS");
    let drop = at("DROP USER IF EXISTS 'app-gone.app-db'@'127.0.0.1';");
    let create = at("CREATE DATABASE IF NOT EXISTS");
    assert!(
        lock < definers && definers < drop && drop < create,
        "{calls}"
    );
    assert_eq!(
        calls.matches("performance_schema.threads").count(),
        2,
        "{calls}"
    );
    assert!(
        calls.rfind("performance_schema.threads").unwrap() < create,
        "{calls}"
    );
}

#[test]
fn a_mysql_client_that_fails_fails_the_provisioning_and_names_it() {
    let (dir, result) = run_scripted("CREATE DATABASE", 1);
    let error = result.unwrap_err().to_string();
    let client = dir.path().join("mysql").display().to_string();
    assert!(
        error.contains(&format!(
            "{client} exited with an error, which it wrote above"
        )),
        "{error}"
    );
}

#[test]
fn the_session_listing_names_client_connections_only() {
    // MySQL's own foreground threads, such as the event scheduler, have a
    // processlist id too, and KILL refuses them with ERROR 1094.
    assert!(
        super::SESSIONS.contains("NAME = 'thread/sql/one_connection'"),
        "{}",
        super::SESSIONS
    );
}

#[test]
fn a_run_stopped_after_the_lock_is_finished_by_the_next_up() {
    let dir = tempfile::tempdir().unwrap();
    // The first run locks the stale account and dies at the definer query,
    // before it drops the account or creates anything.
    let error = run_scripted_in(dir.path(), "information_schema.TRIGGERS", 1).unwrap_err();
    assert!(
        error.to_string().contains("exited with an error"),
        "{error}"
    );
    let first = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(first.contains("ACCOUNT LOCK;"), "{first}");
    assert!(!first.contains("DROP USER"), "{first}");
    assert!(!first.contains("CREATE DATABASE"), "{first}");

    // The next run lists the account again and repeats every step before
    // its first create.
    run_scripted_in(dir.path(), "never", 0).unwrap();
    let all = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    let second = &all[first.len()..];
    let at = |text: &str| {
        second
            .find(text)
            .unwrap_or_else(|| panic!("no {text} in {second}"))
    };
    let lock = at("ALTER USER IF EXISTS 'app-gone.app-db'@'127.0.0.1' ACCOUNT LOCK;");
    let sessions = at("performance_schema.threads");
    let definers = at("information_schema.TRIGGERS");
    let drop = at("DROP USER IF EXISTS 'app-gone.app-db'@'127.0.0.1';");
    let create = at("CREATE DATABASE IF NOT EXISTS");
    assert!(
        lock < sessions && sessions < definers && definers < drop && drop < create,
        "{second}"
    );
}

/// Writes a fake `mysql` into `dir` that lists the session 42 of the
/// stale account `app-gone.app-db` whenever it is asked for the sessions,
/// refuses every KILL, and appends its standard input to `calls`.
fn unkillable_client(dir: &Path) -> std::path::PathBuf {
    let client = dir.join("mysql");
    let calls = dir.join("calls");
    std::fs::write(
        &client,
        format!(
            "#!/bin/sh\ninput=$(cat)\nprintf '%s\\n--\\n' \"$input\" >> {calls}\ncase \"$input\" in *KILL*) echo 'ERROR 1095 (HY000): You are not owner of thread 42' >&2; exit 1;; esac\ncase \"$input\" in *'FROM mysql.user'*) printf 'app-gone.app-db\\t127.0.0.1\\n';; *performance_schema.threads*) printf '42\\tapp-gone.app-db\\n';; esac\nexit 0\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
    client
}

#[test]
fn a_session_of_a_removed_account_that_cannot_be_ended_fails_the_provisioning() {
    let dir = tempfile::tempdir().unwrap();
    let data = ServiceData::at(dir.path().join("services"));
    std::fs::create_dir_all(data.mysql_run()).unwrap();
    let client = unkillable_client(dir.path());
    let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    manifest.mysql_prefix = Some("app".to_owned());
    let spec = MysqlSpec::of(&manifest, &client, Some(&data)).unwrap();
    let secret = ServiceSecret::from_hex(SECRET).unwrap();
    let error = provision(
        &spec,
        Some(&secret),
        Instant::now() + Duration::from_secs(30),
        &mut |_| {},
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("42 (app-gone.app-db)"), "{error}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(!calls.contains("CREATE DATABASE"), "{calls}");
}
