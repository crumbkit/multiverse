#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that a fake client writes, and the real clock"
)]

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use secrecy::ExposeSecret;

use super::kept::{
    Kept, MOST_NAMED, OBJECTS, Object, kept, kept_accounts, kept_line, kept_warning,
    remove_left_dirs,
};
use super::{MysqlSpec, drops, locks, provision};
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::manifest::Manifest;
use crate::service::native::mysql;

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
fn mysql_spec_lists_every_need_of_a_manifest_without_a_clash() {
    for prefix in [None, Some("app")] {
        let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
        manifest.mysql_prefix = prefix.map(str::to_owned);
        let needs = mysql::needs(&manifest);
        assert_eq!(needs.len(), 4, "two processes' needs and two tasks' rows");
        let spec = spec(prefix, None);
        assert_eq!(spec.accounts.len(), needs.len());
        for need in needs {
            assert_eq!(spec.accounts.get(&need.account), Some(&need.database));
        }
    }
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
        spec.words(&data.mysql_run().join("client.cnf")),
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
            web.expose_secret(),
            web.expose_secret()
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
    let words = spec.words(&data.mysql_run().join("client.cnf"))[1..].join(" ");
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
        !calls.contains(secret.password("mxv-admin").expose_secret()),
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
            "\"{client}\" exited with an error, which it wrote above"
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
    assert!(error.contains("42 (\"app-gone.app-db\")"), "{error}");
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(!calls.contains("CREATE DATABASE"), "{calls}");
}

/// Returns the rows that [`OBJECTS`] lists for the account `definer`: one
/// row for each of `objects`, a schema, a kind and a name, each with the
/// count `total`.
fn object_rows(definer: &str, objects: &[(&str, &str, &str)], total: usize) -> Vec<Vec<String>> {
    objects
        .iter()
        .map(|(schema, kind, name)| {
            vec![
                definer.to_owned(),
                (*schema).to_owned(),
                (*kind).to_owned(),
                (*name).to_owned(),
                total.to_string(),
            ]
        })
        .collect()
}

fn object(schema: &str, kind: &str, name: &str) -> Object {
    Object {
        schema: schema.to_owned(),
        kind: kind.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn kept_names_each_stale_account_with_the_objects_it_defines() {
    let spec = spec(Some("app"), None);
    let stale = spec.stale(&rows(&[
        &["app-web.app-db", "127.0.0.1"],
        &["app-gone.app-db", "127.0.0.1"],
        &["app-idle.app-db", "127.0.0.1"],
    ]));
    let mut listed = object_rows(
        "app-gone.app-db@127.0.0.1",
        &[("app-db", "event", "tick"), ("app-db", "trigger", "copy")],
        2,
    );
    listed.extend(object_rows(
        "app-web.app-db@127.0.0.1",
        &[("app-db", "view", "v")],
        1,
    ));
    assert_eq!(
        kept(&stale, &listed),
        [Kept {
            user: "app-gone.app-db".to_owned(),
            host: "127.0.0.1".to_owned(),
            objects: vec![
                object("app-db", "event", "tick"),
                object("app-db", "trigger", "copy")
            ],
            total: 2,
        }]
    );
}

#[test]
fn an_account_that_a_need_names_is_not_kept_even_when_it_defines_a_trigger() {
    let spec = spec(Some("app"), None);
    let stale = spec.stale(&rows(&[&["app-web.app-db", "127.0.0.1"]]));
    let listed = object_rows(
        "app-web.app-db@127.0.0.1",
        &[("app-db", "trigger", "copy")],
        1,
    );
    assert_eq!(kept(&stale, &listed), []);
}

#[test]
fn mysql_own_accounts_are_never_reported_as_kept() {
    let spec = spec(Some("app"), None);
    let stale = spec.stale(&rows(&[
        &["mysql.sys", "localhost"],
        &["mysql.session", "localhost"],
        &["mysql.infoschema", "localhost"],
        &["mxv-admin", "localhost"],
    ]));
    let mut listed = object_rows("mysql.sys@localhost", &[("sys", "view", "version")], 1);
    listed.extend(object_rows(
        "mxv-admin@localhost",
        &[("app-db", "event", "e")],
        1,
    ));
    assert_eq!(kept(&stale, &listed), []);
}

fn one_kept(objects: Vec<Object>, total: usize) -> Kept {
    Kept {
        user: "api-web.api-db".to_owned(),
        host: "127.0.0.1".to_owned(),
        objects,
        total,
    }
}

#[test]
fn a_kept_line_escapes_control_characters_in_an_object_name() {
    // The client's batch mode writes a tab as `\t`; an escape byte reaches
    // it as it is.
    let spec = spec(Some("app"), None);
    let stale = spec.stale(&rows(&[&["app-gone.app-db", "127.0.0.1"]]));
    let listed = object_rows(
        "app-gone.app-db@127.0.0.1",
        &[("app-db", "trigger", "a\u{1b}[2Jb\\tc")],
        1,
    );
    let found = kept(&stale, &listed);
    let warning = kept_warning(&found[0]);
    assert!(
        warning.contains("\"app-db\".\"a\\u{1b}[2Jb\\u{9}c\""),
        "{warning}"
    );
    assert!(!warning.chars().any(char::is_control), "{warning}");
    let line = kept_line(&found[0]);
    assert!(
        line.contains("\"app-db\".\"a\\u{1b}[2Jb\\u{9}c\""),
        "{line}"
    );
}

#[test]
fn a_kept_line_shows_a_name_with_a_quotation_mark_and_backticks_escaped() {
    let name = "copy`y\"z `q` w";
    let kept = one_kept(vec![object("api-db", "trigger", name)], 1);
    for text in [kept_warning(&kept), kept_line(&kept)] {
        assert!(
            text.contains("\"copy\\u{60}y\\\"z \\u{60}q\\u{60} w\""),
            "{text}"
        );
    }
}

#[test]
fn a_kept_line_escapes_an_arabic_letter_mark_in_the_user_name() {
    let kept = Kept {
        user: "a\u{61c}b".to_owned(),
        ..one_kept(vec![object("api-db", "trigger", "copy")], 1)
    };
    let warning = kept_warning(&kept);
    assert!(
        warning.starts_with("the MySQL account \"a\\u{61c}b\" is no longer used"),
        "{warning:?}"
    );
    let line = kept_line(&kept);
    assert!(
        line.starts_with("mysql account \"a\\u{61c}b\" is no longer used"),
        "{line:?}"
    );
}

#[test]
fn a_kept_line_keeps_an_ordinary_name_whole() {
    let kept = one_kept(
        vec![
            object("api-db", "trigger", "copy"),
            object("api-db", "event", "tick"),
        ],
        2,
    );
    assert_eq!(
        kept_warning(&kept),
        "the MySQL account \"api-web.api-db\" is no longer used but stays locked, because it owns the trigger \"api-db\".\"copy\" and the event \"api-db\".\"tick\", which still run with its rights; drop them and the next `mxv-provision` run removes the account"
    );
    assert_eq!(
        kept_line(&kept),
        "mysql account \"api-web.api-db\" is no longer used but stays locked, because it owns the trigger \"api-db\".\"copy\" and the event \"api-db\".\"tick\", which still run with its rights; drop them and the next mxv-provision run removes the account"
    );
    let single = one_kept(vec![object("api-db", "trigger", "copy")], 1);
    assert_eq!(
        kept_warning(&single),
        "the MySQL account \"api-web.api-db\" is no longer used but stays locked, because it owns the trigger \"api-db\".\"copy\", which still runs with its rights; drop it and the next `mxv-provision` run removes the account"
    );
}

fn numbered(count: usize) -> Vec<Object> {
    (0..count)
        .map(|n| object("api-db", "view", &format!("v{n}")))
        .collect()
}

#[test]
fn a_kept_line_names_ten_objects_and_counts_the_rest() {
    let kept = one_kept(numbered(MOST_NAMED), 47);
    let warning = kept_warning(&kept);
    assert!(
        warning.contains(
            "the view \"api-db\".\"v8\", the view \"api-db\".\"v9\" and 37 more objects, which still run"
        ),
        "{warning}"
    );
    assert_eq!(warning.matches("the view").count(), 10, "{warning}");
    let one_more = kept_warning(&one_kept(numbered(MOST_NAMED), 11));
    assert!(one_more.contains(" and 1 more object, which"), "{one_more}");
}

#[test]
fn a_kept_line_with_ten_objects_counts_nothing() {
    let warning = kept_warning(&one_kept(numbered(MOST_NAMED), 10));
    assert!(
        warning.contains(
            ", the view \"api-db\".\"v8\" and the view \"api-db\".\"v9\", which still run"
        ),
        "{warning}"
    );
    assert!(!warning.contains("more"), "{warning}");
}

#[test]
fn the_object_query_lists_schema_kind_and_name_of_views_triggers_routines_and_events() {
    for part in [
        "TABLE_SCHEMA AS s, 'view' AS k, TABLE_NAME AS n FROM information_schema.VIEWS",
        "TRIGGER_SCHEMA, 'trigger', TRIGGER_NAME FROM information_schema.TRIGGERS",
        "ROUTINE_SCHEMA, 'routine', ROUTINE_NAME FROM information_schema.ROUTINES",
        "EVENT_SCHEMA, 'event', EVENT_NAME FROM information_schema.EVENTS",
        "SELECT DEFINER, s, k, n, total FROM",
        "WHERE r <= 10",
    ] {
        assert!(OBJECTS.contains(part), "{part} is not in {OBJECTS}");
    }
}

/// Writes a fake `mysql` into `dir` that appends its standard input to
/// `calls`, lists the account `app-gone.app-db`@`127.0.0.1` when asked
/// for the accounts, lists it as a definer when `defines` is set, and then
/// lists its trigger `trigger` and event.
fn defining_client(dir: &Path, defines: bool, trigger: &str) -> std::path::PathBuf {
    let client = dir.join("mysql");
    let calls = dir.join("calls");
    let definer = if defines {
        format!(
            "*'SELECT DEFINER FROM'*) printf 'app-gone.app-db@127.0.0.1\\n';;\n*'ROW_NUMBER()'*) printf 'app-gone.app-db@127.0.0.1\\tapp-db\\tevent\\ttick\\t2\\napp-gone.app-db@127.0.0.1\\tapp-db\\ttrigger\\t{trigger}\\t2\\n';;\n"
        )
    } else {
        String::new()
    };
    std::fs::write(
        &client,
        format!(
            "#!/bin/sh\ninput=$(cat)\nprintf '%s\\n--\\n' \"$input\" >> {calls}\ncase \"$input\" in\n*'FROM mysql.user'*) printf 'app-gone.app-db\\t127.0.0.1\\n';;\n{definer}esac\nexit 0\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
    client
}

/// Runs the provisioning with [`defining_client`] and the trigger `copy`,
/// and returns its log and the client's calls.
fn provision_logged(defines: bool) -> (Vec<String>, String) {
    provision_logged_with(defines, "copy")
}

/// Runs the provisioning with [`defining_client`] and the trigger
/// `trigger`, and returns its log and the client's calls.
fn provision_logged_with(defines: bool, trigger: &str) -> (Vec<String>, String) {
    let dir = tempfile::tempdir().unwrap();
    let data = ServiceData::at(dir.path().join("services"));
    std::fs::create_dir_all(data.mysql_run()).unwrap();
    let client = defining_client(dir.path(), defines, trigger);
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
    (logged, calls)
}

#[test]
fn a_run_that_keeps_an_account_logs_it_with_its_objects() {
    let (logged, calls) = provision_logged(true);
    assert_eq!(
        logged,
        [
            "mysql account \"app-gone.app-db\" is no longer used but stays locked, because it owns the event \"app-db\".\"tick\" and the trigger \"app-db\".\"copy\", which still run with its rights; drop them and the next mxv-provision run removes the account",
            "mysql databases app-api_db, app-db and their accounts exist",
        ]
    );
    assert!(!calls.contains("DROP USER"), "{calls}");
}

#[test]
fn a_run_that_keeps_nothing_logs_only_its_databases() {
    let (logged, calls) = provision_logged(false);
    assert_eq!(
        logged,
        ["mysql databases app-api_db, app-db and their accounts exist"]
    );
    assert!(
        calls.contains("DROP USER IF EXISTS 'app-gone.app-db'@'127.0.0.1';"),
        "{calls}"
    );
    assert!(!calls.contains("ROW_NUMBER()"), "{calls}");
}

/// A workspace's service data with a server socket, and a fake `mysql`
/// for `mxv up`'s query: it appends its arguments, its login-file and
/// client variables, and the permission bits of its option file and that
/// file's directory to `calls`, then lists the account
/// `app-gone.app-db`@`127.0.0.1` with its trigger `copy`, or exits with 1
/// when `fail` is set.
struct UpQuery {
    dir: tempfile::TempDir,
    spec: MysqlSpec,
}

impl UpQuery {
    fn new(fail: bool) -> Self {
        Self::with_trigger(fail, "copy")
    }

    /// As [`UpQuery::new`], with the trigger named `trigger`.
    fn with_trigger(fail: bool, trigger: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = ServiceData::at(dir.path().join("services"));
        std::fs::create_dir_all(data.mysql_run()).unwrap();
        let client = dir.path().join("mysql");
        let calls = dir.path().join("calls");
        let ending = if fail {
            "echo 'ERROR 2002 (HY000): no server' >&2; exit 1\n".to_owned()
        } else {
            format!(
                "case \"$input\" in *'FROM mysql.user'*) printf 'app-gone.app-db\\t127.0.0.1\\n';; *'ROW_NUMBER()'*) printf 'app-gone.app-db@127.0.0.1\\tapp-db\\ttrigger\\t{trigger}\\t1\\n';; esac\nexit 0\n"
            )
        };
        std::fs::write(
            &client,
            format!(
                "#!/bin/sh\ninput=$(cat)\nfile=${{1#--defaults-file=}}\n{{ echo \"args $*\"; echo \"login ${{MYSQL_TEST_LOGIN_FILE-unset}}\"; echo \"host ${{MYSQL_HOST-unset}} ${{MYSQL_TCP_PORT-unset}} ${{MYSQL_UNIX_PORT-unset}} ${{MYSQL_PWD-unset}}\"; echo \"file $(ls -l \"$file\" | cut -c1-10)\"; echo \"dir $(ls -ld \"$(dirname \"$file\")\" | cut -c1-10)\"; }} >> {calls}\n{ending}",
                calls = calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut manifest = Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
        manifest.mysql_prefix = Some("app".to_owned());
        let spec = MysqlSpec::of(&manifest, &client, Some(&data)).unwrap();
        std::fs::write(&spec.socket, "").unwrap();
        Self { dir, spec }
    }

    fn run(&self) -> Vec<String> {
        kept_accounts(&self.spec, &ServiceSecret::from_hex(SECRET).unwrap())
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }

    /// Returns the names in `mysql.run/` other than the socket.
    fn left(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.spec.run)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "mysqld.sock")
            .collect();
        names.sort();
        names
    }
}

#[test]
fn ups_query_removes_its_option_file_and_directory_also_when_a_call_fails() {
    let query = UpQuery::new(true);
    assert_eq!(query.run(), Vec::<String>::new());
    let calls = query.calls();
    assert!(calls.contains("file -rw-------"), "{calls}");
    assert_eq!(query.left(), Vec::<String>::new());
}

#[test]
fn ups_query_removes_its_option_file_and_directory_when_it_succeeds() {
    let query = UpQuery::new(false);
    assert_eq!(
        query.run(),
        [
            "the MySQL account \"app-gone.app-db\" is no longer used but stays locked, because it owns the trigger \"app-db\".\"copy\", which still runs with its rights; drop it and the next `mxv-provision` run removes the account"
        ]
    );
    let calls = query.calls();
    assert!(calls.contains("file -rw-------"), "{calls}");
    assert!(calls.contains("dir drwx------"), "{calls}");
    assert_eq!(query.left(), Vec::<String>::new());
}

#[test]
fn ups_query_leaves_an_existing_client_cnf_byte_identical() {
    let query = UpQuery::new(false);
    let client_cnf = query.spec.run.join("client.cnf");
    let bytes = b"[client]\nuser=mxv-admin\npassword=provisioning\n";
    std::fs::write(&client_cnf, bytes).unwrap();
    std::fs::set_permissions(&client_cnf, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(query.run().len(), 1);
    assert_eq!(std::fs::read(&client_cnf).unwrap(), bytes);
    let calls = query.calls();
    assert!(
        !calls.contains(&format!("--defaults-file={} ", client_cnf.display())),
        "{calls}"
    );
    assert_eq!(query.left(), ["client.cnf"]);
}

#[test]
fn ups_query_creates_no_client_cnf_when_none_existed() {
    let query = UpQuery::new(false);
    assert_eq!(query.run().len(), 1);
    assert!(!query.spec.run.join("client.cnf").exists());
    let calls = query.calls();
    assert!(
        !calls.contains(&format!(
            "--defaults-file={} ",
            query.spec.run.join("client.cnf").display()
        )),
        "{calls}"
    );
}

/// Trigger names that a unit chose, each with the text that the up warning
/// and the log line show for it: a right-to-left override, and an escape
/// sequence with the eight-bit control sequence introducer.
const UNSAFE_TRIGGERS: [(&str, &str); 2] = [
    ("a\u{202e}b", "a\\u{202e}b"),
    ("a\u{1b}[2Jb\u{9b}c", "a\\u{1b}[2Jb\\u{9b}c"),
];

#[test]
fn ups_warning_escapes_a_trigger_name_that_reorders_or_rewrites_the_terminal() {
    for (trigger, shown) in UNSAFE_TRIGGERS {
        let query = UpQuery::with_trigger(false, trigger);
        assert_eq!(
            query.run(),
            [format!(
                "the MySQL account \"app-gone.app-db\" is no longer used but stays locked, because it owns the trigger \"app-db\".\"{shown}\", which still runs with its rights; drop it and the next `mxv-provision` run removes the account"
            )]
        );
    }
}

#[test]
fn the_provision_log_escapes_a_trigger_name_that_reorders_or_rewrites_the_terminal() {
    for (trigger, shown) in UNSAFE_TRIGGERS {
        let (logged, _) = provision_logged_with(true, trigger);
        assert_eq!(
            logged,
            [
                format!(
                    "mysql account \"app-gone.app-db\" is no longer used but stays locked, because it owns the event \"app-db\".\"tick\" and the trigger \"app-db\".\"{shown}\", which still run with its rights; drop them and the next mxv-provision run removes the account"
                ),
                "mysql databases app-api_db, app-db and their accounts exist".to_owned(),
            ]
        );
    }
}

#[test]
fn a_leftover_up_directory_is_removed_and_a_file_of_such_a_name_stays() {
    let query = UpQuery::new(true);
    let left = query.spec.run.join("up-abc123");
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("client.cnf"), "[client]\npassword=old\n").unwrap();
    std::fs::write(query.spec.run.join("up-file"), "kept").unwrap();
    remove_left_dirs(&query.spec.run);
    assert_eq!(query.left(), ["up-file"]);
}

#[test]
fn ups_query_passes_host_and_socket_and_a_missing_login_file() {
    let query = UpQuery::new(false);
    query.run();
    let calls = query.calls();
    let login = query.spec.run.join("no-login-file");
    let mut count = 0;
    for line in calls.lines() {
        if let Some(args) = line.strip_prefix("args ") {
            count += 1;
            let (file, rest) = args.split_once(' ').unwrap();
            let file = Path::new(file.strip_prefix("--defaults-file=").unwrap());
            assert_eq!(file.parent().unwrap().parent().unwrap(), query.spec.run);
            assert!(
                file.parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("up-"),
                "{args}"
            );
            assert_eq!(
                rest,
                format!(
                    "--host=localhost --socket={} --protocol=SOCKET --connect-timeout=10 --batch --skip-column-names",
                    query.spec.socket.display()
                )
            );
        } else if let Some(file) = line.strip_prefix("login ") {
            assert_eq!(Path::new(file), login);
        } else if let Some(variables) = line.strip_prefix("host ") {
            assert_eq!(variables, "unset unset unset unset");
        }
    }
    // The accounts and the objects.
    assert_eq!(count, 2, "{calls}");
    assert!(!login.exists());
}
