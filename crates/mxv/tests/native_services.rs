//! End-to-end tests of the `native` service kinds, which run a server
//! from the host's PATH as a host app of each workspace: `up` of a
//! postgres service starts `mxv-postgres` with the workspace's own
//! cluster, creates the service's database and the process's role, and
//! gives the process the connection variables. The tests use the
//! PostgreSQL that the test runner's PATH holds, and skip with a line that
//! says so when it holds none, unless `MXV_REQUIRE_HOST_BINARIES` is set,
//! as CI sets it after it installs PostgreSQL.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that they and the code under test write, read the test runner's PATH and run psql"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// Returns the directory of the test runner's PATH that holds `postgres`,
/// `initdb` and `psql`, or `None`, and says that the test skips, when none
/// does and `MXV_REQUIRE_HOST_BINARIES` is unset.
fn postgres_directory(test: &str) -> Option<PathBuf> {
    host_directory(test, &[&["postgres", "initdb", "psql"]])
}

/// Returns the first directory of the test runner's PATH that holds every
/// program of one of `sets`, or `None`, and says that the test skips, when
/// none does and `MXV_REQUIRE_HOST_BINARIES` is unset.
fn host_directory(test: &str, sets: &[&[&str]]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find(|dir| {
        sets.iter()
            .any(|set| set.iter().all(|program| dir.join(program).is_file()))
    });
    if found.is_none() {
        let wanted: Vec<String> = sets.iter().map(|set| set.join(", ")).collect();
        let wanted = wanted.join(" or ");
        assert!(
            std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
            "{test}: no directory of PATH holds {wanted}"
        );
        println!("skipping {test}: no directory of PATH holds {wanted}");
    }
    found
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories and a PATH that holds the host's server. It stops every workspace
/// it made when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The PATH of each run of mxv: the directory of the host's server,
    /// then git's.
    path: String,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    fn new(server: &Path) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        repository(&dir.path().canonicalize().unwrap());
        let setup = Self {
            dir,
            path: format!("{}:{PATH}", server.display()),
            ports: PortBlock::claim(),
        };
        let config = setup.root().join("config/mxv/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, setup.ports.config_line()).unwrap();
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name).join("app")
    }

    /// Creates the workspace `name` with `manifest` as its `mxv.toml`.
    fn workspace(&self, name: &str, manifest: &str) {
        let (exit, document) = self.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        fs::write(self.checkout(name).join("mxv.toml"), manifest).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", &self.path)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
            .env("PGPASSWORD", "from-the-caller")
            .env("AWS_PROFILE", "production")
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Returns the variables that the process of `name` saved, by name.
    fn saved(&self, name: &str) -> Vec<(String, String)> {
        self.saved_in(name, "env.txt")
    }

    /// Returns the variables that a process of the workspace `name` saved
    /// in `file` of its checkout, by name.
    fn saved_in(&self, name: &str, file: &str) -> Vec<(String, String)> {
        fs::read_to_string(self.checkout(name).join(file))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(variable, value)| (variable.to_owned(), value.to_owned()))
            .collect()
    }
}

impl Drop for Setup {
    /// Stops each workspace, then sends SIGKILL to the group of every
    /// process whose command line names the temporary directory, which
    /// the server's data directory puts in its own.
    fn drop(&mut self) {
        let (_, listed) = self.json(&["list"]);
        for row in listed["data"].as_array().cloned().unwrap_or_default() {
            let _ = self.json(&["down", "-w", row["name"].as_str().unwrap_or_default()]);
        }
        let root = self.root().display().to_string();
        let Ok(table) = Command::new("ps")
            .args(["-A", "-o", "pgid=,command="])
            .env("PATH", PATH)
            .output()
        else {
            return;
        };
        for line in String::from_utf8_lossy(&table.stdout).lines() {
            if let Some(group) = line.split_whitespace().next()
                && line.contains(&root)
            {
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{group}")])
                    .env("PATH", PATH)
                    .output();
            }
        }
    }
}

/// The script of the process `web`, which saves its environment, creates a
/// table in its database through psql with only the variables mxv gave
/// it, and saves its role, its database and the table's owner.
const WEB: &str = r#"set -e
env | sort > env.txt
psql -X -q -tA -c 'create table if not exists notes (id int)' -c "select session_user || ' ' || current_database() || ' ' || tableowner from pg_tables where tablename = 'notes'" > who.txt
echo checked
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns `text` as a TOML basic string.
fn toml_string(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// A manifest with the postgres service `db` and the process `web`, which
/// needs it.
fn manifest() -> String {
    format!(
        r#"[service.db]
kind = "postgres"
env = {{ DATABASE_URL = "{{url}}" }}

[processes.web]
argv = ["sh", "-c", {script}]
needs = ["db"]
ready = {{ log = "^checked$", timeout_seconds = 120 }}
"#,
        script = toml_string(WEB)
    )
}

/// Returns the script of a process that saves its environment in `file`
/// and then waits.
fn saver(file: &str) -> String {
    format!("set -e\nenv | sort > {file}\necho checked\ntrap 'exit 0' TERM\nsleep 600 & wait")
}

/// Returns the manifest section of the process `name`, which saves its
/// environment in `<name>.env` and needs `needs`.
fn saving_process(name: &str, needs: &[&str]) -> String {
    let needs: Vec<String> = needs.iter().map(|need| toml_string(need)).collect();
    format!(
        "[processes.{name}]\nargv = [\"sh\", \"-c\", {script}]\nneeds = [{needs}]\nready = {{ log = \"^checked$\", timeout_seconds = 120 }}\n\n",
        script = toml_string(&saver(&format!("{name}.env"))),
        needs = needs.join(", ")
    )
}

/// The postgres services `db` and `audit`, which bind their URLs to
/// `DB_URL` and `AUDIT_URL`, since a process that needs both receives no
/// libpq variable.
const TWO_SERVICES: &str = "[service.db]\nkind = \"postgres\"\nenv = { DB_URL = \"{url}\" }\n\n[service.audit]\nkind = \"postgres\"\nenv = { AUDIT_URL = \"{url}\" }\n\n";

/// Returns the value of `variable` in `saved`.
fn value<'a>(saved: &'a [(String, String)], variable: &str) -> &'a str {
    saved
        .iter()
        .find(|(name, _)| name == variable)
        .map(|(_, value)| value.as_str())
        .unwrap_or_else(|| panic!("no {variable} in {saved:?}"))
}

/// Runs `psql` from `postgres` as `web` with `password` against the
/// database `db` of the server on `port`, and reports whether it logged in.
fn logs_in(postgres: &Path, port: &str, password: &str) -> bool {
    logs_in_as(postgres, port, "web", "db", password)
}

/// Runs `psql` from `postgres` as `role` with `password` against the
/// database `database` of the server on `port`, and reports whether it
/// logged in.
fn logs_in_as(postgres: &Path, port: &str, role: &str, database: &str, password: &str) -> bool {
    Command::new(postgres.join("psql"))
        .args(["-X", "-tA", "-c", "select 1"])
        .env_clear()
        .env("PATH", PATH)
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port)
        .env("PGDATABASE", database)
        .env("PGUSER", role)
        .env("PGPASSWORD", password)
        .env("PGCONNECT_TIMEOUT", "10")
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn two_workspaces_get_separate_clusters_and_each_process_reaches_its_database() {
    let Some(postgres) = postgres_directory("two_workspaces_get_separate_clusters") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let names = ["mxvtest-pg-one", "mxvtest-pg-two"];
    for name in names {
        setup.workspace(name, &manifest());
        let (exit, document) = setup.json(&["up", "-w", name]);
        assert_eq!(exit, 0, "{document}");
        let listed: Vec<&str> = document["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect();
        assert_eq!(listed, ["mxv-postgres", "mxv-provision", "web"]);
        let who = fs::read_to_string(setup.checkout(name).join("who.txt")).unwrap();
        assert_eq!(who.trim(), "web db mxv-db-db");
    }

    let one = setup.saved(names[0]);
    let two = setup.saved(names[1]);
    assert_ne!(value(&one, "PGPORT"), value(&two, "PGPORT"));
    assert_ne!(value(&one, "PGPASSWORD"), value(&two, "PGPASSWORD"));
    assert_ne!(value(&one, "PGPASSWORD"), "from-the-caller");
    assert_eq!(value(&one, "PGUSER"), "web");
    assert_eq!(value(&one, "PGDATABASE"), "db");
    assert_eq!(
        value(&one, "DATABASE_URL"),
        format!(
            "postgres://web:{}@127.0.0.1:{}/db",
            value(&one, "PGPASSWORD"),
            value(&one, "PGPORT")
        )
    );
    assert!(
        !one.iter().any(|(variable, _)| variable.starts_with("AWS_")),
        "{one:?}"
    );

    // Each cluster admits its own workspace's password and refuses the
    // other's.
    assert!(logs_in(
        &postgres,
        value(&two, "PGPORT"),
        value(&two, "PGPASSWORD")
    ));
    assert!(!logs_in(
        &postgres,
        value(&two, "PGPORT"),
        value(&one, "PGPASSWORD")
    ));

    // A second `up` keeps the cluster and its table.
    let (exit, document) = setup.json(&["up", "-w", names[0]]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["down", "-w", names[0]]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["up", "-w", names[0]]);
    assert_eq!(exit, 0, "{document}");
    let who = fs::read_to_string(setup.checkout(names[0]).join("who.txt")).unwrap();
    assert_eq!(who.trim(), "web db mxv-db-db");
}

/// Returns the port and password of the URL that `saved` holds in
/// `variable`, `postgres://<role>:<password>@127.0.0.1:<port>/<service>`.
fn login(saved: &[(String, String)], variable: &str) -> (String, String) {
    let url = value(saved, variable);
    let (_, rest) = url.split_once("://").unwrap();
    let (user, rest) = rest.split_once('@').unwrap();
    let (_, password) = user.split_once(':').unwrap();
    let (address, _) = rest.split_once('/').unwrap();
    let (_, port) = address.rsplit_once(':').unwrap();
    (port.to_owned(), password.to_owned())
}

#[test]
fn a_process_reaches_only_the_database_of_the_service_it_needs() {
    let Some(postgres) = postgres_directory("a_process_reaches_only_the_database") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-apart";
    setup.workspace(
        name,
        &format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", &["db"]),
            saving_process("worker", &["audit"])
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "AUDIT_URL");
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    assert!(logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(!logs_in_as(&postgres, &port, "worker", "db", &worker));
}

#[test]
fn a_process_that_loses_a_need_can_no_longer_reach_that_database_and_the_others_still_can() {
    let Some(postgres) = postgres_directory("a_process_that_loses_a_need") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-revoke";
    setup.workspace(
        name,
        &format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", &["db", "audit"]),
            saving_process("worker", &["db"])
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    assert!(logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
    assert!(logs_in_as(&postgres, &port, "worker", "postgres", &worker));

    // `web` no longer needs `audit`, and `worker` leaves the manifest.
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        format!("{TWO_SERVICES}{}", saving_process("web", &["db"])),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(!logs_in_as(&postgres, &port, "worker", "db", &worker));
    assert!(!logs_in_as(&postgres, &port, "worker", "postgres", &worker));
}

/// Runs the single-user `postgres` of `postgres` on the cluster in `dir`
/// with `settings`, feeds it an `ALTER ROLE` with `password` that fails,
/// and returns what it wrote.
fn failed_alter(postgres: &Path, dir: &Path, settings: &[&str], password: &str) -> String {
    let mut command = std::process::Command::new(postgres.join("postgres"));
    command
        .args(["--single", "-D"])
        .arg(dir)
        .args(["-c", "unix_socket_directories="])
        .args(settings)
        .arg("postgres")
        .env_clear()
        .env("PATH", PATH)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    {
        use std::io::Write as _;
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "ALTER ROLE \"nobody\" PASSWORD '{password}'").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_failing_statement_under_log_min_error_statement_panic_leaves_no_password_in_the_log() {
    let Some(postgres) = postgres_directory("a_failing_statement_leaves_no_password") else {
        return;
    };
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let cluster = dir.path().join("cluster");
    let made = Command::new(postgres.join("initdb"))
        .arg("-D")
        .arg(&cluster)
        .args(["-U", "mxv-admin", "--no-locale", "--encoding=UTF8"])
        .env_clear()
        .env("PATH", PATH)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let password = ["not", "-a-", "real", "-one"].concat();
    // The setting that mxv passes keeps the statement out of the log.
    let quiet = failed_alter(
        &postgres,
        &cluster,
        &["-c", "log_min_error_statement=panic"],
        &password,
    );
    assert!(quiet.contains("does not exist"), "{quiet}");
    assert!(!quiet.contains(&password), "{quiet}");
    // Without it, PostgreSQL logs the statement with the password.
    let loud = failed_alter(&postgres, &cluster, &[], &password);
    assert!(
        loud.contains(&password),
        "the default log left the statement out"
    );
}

/// Returns the port and the database index of the URL that `saved` holds
/// in `variable`, `redis://127.0.0.1:<port>/<index>`.
fn redis_address(saved: &[(String, String)], variable: &str) -> (u16, String) {
    let url = value(saved, variable);
    let rest = url.strip_prefix("redis://127.0.0.1:").unwrap();
    let (port, index) = rest.split_once('/').unwrap();
    (port.parse().unwrap(), index.to_owned())
}

/// Sends each of `commands` to the Redis on `port`, as Redis's inline
/// commands, and returns the line of each reply, with a bulk string's value
/// in place of its length.
fn redis(port: u16, commands: &[&str]) -> Vec<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut replies = Vec::new();
    for command in commands {
        write!(stream, "{command}\r\n").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.starts_with('$') && !line.starts_with("$-1") {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        replies.push(line.trim_end().to_owned());
    }
    replies
}

#[test]
fn two_redis_services_get_different_indexes() {
    let Some(redis_dir) = host_directory(
        "two_redis_services_get_different_indexes",
        &[&["redis-server"], &["valkey-server"]],
    ) else {
        return;
    };
    let setup = Setup::new(&redis_dir);
    let name = "mxvtest-redis";
    setup.workspace(
        name,
        &format!(
            "[service.sessions]\nkind = \"redis\"\nenv = {{ SESSIONS_URL = \"{{url}}\" }}\n\n[service.cache]\nkind = \"redis\"\nenv = {{ CACHE_URL = \"{{url}}\" }}\n\n{}",
            saving_process("web", &["sessions", "cache"])
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let saved = setup.saved_in(name, "web.env");
    let (port, cache) = redis_address(&saved, "CACHE_URL");
    let (same_port, sessions) = redis_address(&saved, "SESSIONS_URL");
    assert_eq!(port, same_port);
    assert_eq!((cache.as_str(), sessions.as_str()), ("0", "1"));
    assert!(
        !saved
            .iter()
            .any(|(variable, _)| variable.starts_with("AWS_")),
        "{saved:?}"
    );

    // A key that one service writes is absent from the other's database.
    let replies = redis(
        port,
        &[
            &format!("SELECT {cache}"),
            "SET shared from-cache",
            &format!("SELECT {sessions}"),
            "GET shared",
            "SET shared from-sessions",
            &format!("SELECT {cache}"),
            "GET shared",
        ],
    );
    assert_eq!(
        replies,
        ["+OK", "+OK", "+OK", "$-1", "+OK", "+OK", "from-cache"]
    );

    // Redis keeps nothing on disk, so `down` and `up` empty it.
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, _) = redis_address(&setup.saved_in(name, "web.env"), "CACHE_URL");
    assert_eq!(redis(port, &["GET shared"]), ["$-1"]);
}

/// The script of a process that saves its environment and sends one
/// message to the SMTP URL it received, with curl.
const SENDER: &str = r#"set -e
env | sort > env.txt
printf 'From: web@example.test\r\nTo: person@example.test\r\nSubject: sent by web\r\n\r\nHello.\r\n' > message.txt
curl -sS --url "$SMTP_URL" --mail-from web@example.test --mail-rcpt person@example.test --upload-file message.txt
echo checked
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns the body of `GET <path>` on the HTTP server at `address`,
/// `127.0.0.1:<port>`.
fn http_get(address: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(
        head.starts_with("HTTP/1.") && head.contains(" 200 "),
        "{head}"
    );
    body.to_owned()
}

#[test]
fn a_message_a_process_sends_appears_in_the_inbox_api() {
    let Some(mailpit) = host_directory(
        "a_message_a_process_sends_appears_in_the_inbox_api",
        &[&["mailpit"]],
    ) else {
        return;
    };
    let setup = Setup::new(&mailpit);
    let name = "mxvtest-smtp";
    setup.workspace(
        name,
        &format!(
            "[service.mail]\nkind = \"smtp\"\nenv = {{ SMTP_URL = \"{{url}}\", MAIL_INBOX = \"{{inbox_url}}\" }}\n\n[processes.web]\nargv = [\"sh\", \"-c\", {script}]\nneeds = [\"mail\"]\nready = {{ log = \"^checked$\", timeout_seconds = 120 }}\n",
            script = toml_string(SENDER)
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let saved = setup.saved(name);
    let smtp = value(&saved, "SMTP_URL");
    let inbox = value(&saved, "MAIL_INBOX");
    assert!(smtp.starts_with("smtp://127.0.0.1:"), "{smtp}");
    let address = inbox.strip_prefix("http://").unwrap();
    assert!(address.starts_with("127.0.0.1:"), "{inbox}");
    assert!(
        !saved
            .iter()
            .any(|(variable, _)| variable.starts_with("AWS_")),
        "{saved:?}"
    );

    let messages: Value = serde_json::from_str(&http_get(address, "/api/v1/messages")).unwrap();
    let subjects: Vec<&str> = messages["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["Subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["sent by web"]);

    // `show` prints both URLs of the inbox.
    let (_, shown) = setup.json(&["show", name, "--long"]);
    let mail = &shown["data"][0]["services"]["mail"];
    assert_eq!(mail["{url}"], smtp);
    assert_eq!(mail["{inbox_url}"], inbox);
}
