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

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/fake_postgres.rs"]
mod fake_postgres;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "the tests type at the terminal themselves, so they use only script_args"
)]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::terminal::script_args;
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
        let dir = build_dir::test_dir();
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
        grants::before(&self.root().join("state/mxv"), args);
        self.ungranted(args)
    }

    /// Returns the command that runs `mxv` with `args` and grants nothing
    /// first, as a run without a terminal whose person granted nothing.
    fn ungranted(&self, args: &[&str]) -> Command {
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables())
    }

    /// Returns the variables of each run of `mxv`.
    fn variables(&self) -> Vec<(String, String)> {
        let root = self.root();
        let at = |name: &str| root.join(name).display().to_string();
        let mut variables = vec![
            ("PATH".to_owned(), self.path.clone()),
            ("HOME".to_owned(), root.display().to_string()),
            ("XDG_CONFIG_HOME".to_owned(), at("config")),
            ("XDG_STATE_HOME".to_owned(), at("state")),
            ("XDG_DATA_HOME".to_owned(), at("data")),
            ("MXV_ROOT".to_owned(), at("workspaces")),
            ("PGPASSWORD".to_owned(), "from-the-caller".to_owned()),
            ("AWS_PROFILE".to_owned(), "production".to_owned()),
        ];
        for (name, value) in GIT_ENV {
            variables.push(((*name).to_owned(), (*value).to_owned()));
        }
        variables
    }

    /// Runs `mxv` with `args` and `--json` at a pseudo-terminal that the
    /// `script` program opens, as a person at a terminal runs it, with
    /// `extra` beside the run's own variables. It grants nothing first and
    /// types `y` at each question. Returns the exit code and what the
    /// terminal showed.
    fn typed_yes(&self, args: &[&str], extra: &[(&str, &str)]) -> (i32, String) {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        words.push("--json".to_owned());
        let mut variables = self.variables();
        variables.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        let mut child = std::process::Command::new("script")
            .args(script_args(&words))
            .env_clear()
            .envs(variables)
            .current_dir(self.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let count = stdout.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            shown.extend_from_slice(&chunk[..count]);
            if String::from_utf8_lossy(&shown).ends_with("[y/N] ") {
                writeln!(stdin, "y").unwrap();
            }
        }
        drop(stdin);
        let status = child.wait().unwrap();
        (
            status.code().unwrap(),
            String::from_utf8_lossy(&shown).into_owned(),
        )
    }

    /// Returns the questions that `shown`, what [`Setup::typed_yes`]
    /// returned, holds, with the answers typed at them: the text up to the
    /// last question's end, with this setup's directory as `<root>`.
    fn asked(&self, shown: &str) -> String {
        let end = shown.rfind("[y/N] ").map_or(0, |at| at + "[y/N] ".len());
        shown[..end]
            .replace("\r\n", "\n")
            .replace(&self.root().display().to_string(), "<root>")
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        Self::json_of(self.command(args), args)
    }

    /// Runs `mxv` with `args` and `--json`, as [`Setup::ungranted`] does,
    /// and returns the exit code and the JSON document.
    fn ungranted_json(&self, args: &[&str]) -> (i32, Value) {
        Self::json_of(self.ungranted(args), args)
    }

    /// Runs `command`, which runs `mxv` with `args`, with `--json`, and
    /// returns the exit code and the JSON document.
    fn json_of(command: Command, args: &[&str]) -> (i32, Value) {
        let output = command.arg("--json").output().unwrap();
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
    // No role of a service without `createdb` reaches the maintenance
    // database, and no process role reaches the template
    // that `CREATE DATABASE` copies; the superuser does, since `up` ran.
    assert!(!logs_in_as(&postgres, &port, "worker", "postgres", &worker));
    assert!(!logs_in_as(
        &postgres,
        &port,
        "worker",
        "template1",
        &worker
    ));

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

/// Runs `sql` through `psql` from `postgres` as `role` with `password` in
/// `database` of the server on `port`, stopping at the first error, and
/// returns what it printed, or its standard error when it fails.
fn run_as(
    postgres: &Path,
    port: &str,
    role: &str,
    database: &str,
    password: &str,
    sql: &str,
) -> Result<String, String> {
    let output = std::process::Command::new(postgres.join("psql"))
        .args(["-X", "-q", "-tA", "-v", "ON_ERROR_STOP=1", "-c", sql])
        .env_clear()
        .env("PATH", PATH)
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port)
        .env("PGDATABASE", database)
        .env("PGUSER", role)
        .env("PGPASSWORD", password)
        .env("PGCONNECT_TIMEOUT", "10")
        .output()
        .unwrap();
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Returns the postgres services `db`, whose `createdb` is `createdb`,
/// and `audit`, which leaves it out, with the process `web`, which needs
/// `db`, and `worker`, which needs `audit`.
fn createdb_manifest(createdb: bool) -> String {
    format!(
        "{}{}{}",
        TWO_SERVICES.replacen(
            "kind = \"postgres\"\n",
            &format!("kind = \"postgres\"\ncreatedb = {createdb}\n"),
            1
        ),
        saving_process("web", &["db"]),
        saving_process("worker", &["audit"])
    )
}

/// Returns the owner of the database `database`, as `web` reads it in
/// `db`, or an empty string when the cluster holds no such database.
fn database_owner(postgres: &Path, port: &str, web: &str, database: &str) -> String {
    run_as(
        postgres,
        port,
        "web",
        "db",
        web,
        &format!("SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = '{database}'"),
    )
    .unwrap()
}

#[test]
fn a_process_of_a_createdb_service_creates_and_drops_a_database_and_one_without_it_is_refused() {
    let Some(postgres) = postgres_directory("a_process_of_a_createdb_service_creates") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "AUDIT_URL");

    // `web` connects to its service's own database and creates and drops
    // a database there, as a test suite that makes its own databases does.
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "CREATE DATABASE db_test",
    )
    .unwrap();
    assert_eq!(
        database_owner(&postgres, &port, &web, "db_test"),
        "mxv-db-db"
    );
    assert!(logs_in_as(&postgres, &port, "web", "db_test", &web));
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "DROP DATABASE db_test WITH (FORCE)",
    )
    .unwrap();
    assert_eq!(database_owner(&postgres, &port, &web, "db_test"), "");

    // `worker` needs `audit`, which leaves `createdb` out.
    let refused = run_as(
        &postgres,
        &port,
        "worker",
        "audit",
        &worker,
        "CREATE DATABASE audit_test",
    )
    .unwrap_err();
    assert!(
        refused.contains("permission denied to create database"),
        "{refused}"
    );
}

#[test]
fn turning_createdb_off_takes_it_away_at_the_next_up_and_keeps_the_databases_the_app_made() {
    let Some(postgres) = postgres_directory("turning_createdb_off_takes_it_away") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-off";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "CREATE DATABASE db_made",
    )
    .unwrap();
    let open = Session::open(&postgres, &port, "web", "postgres", &web);

    fs::write(
        setup.checkout(name).join("mxv.toml"),
        createdb_manifest(false),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let refused = run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "CREATE DATABASE db_later",
    )
    .unwrap_err();
    assert!(
        refused.contains("permission denied to create database"),
        "{refused}"
    );
    assert_eq!(
        database_owner(&postgres, &port, &web, "db_made"),
        "mxv-db-db"
    );
    assert!(logs_in_as(&postgres, &port, "web", "db_made", &web));
    // The access to `postgres` went too, with the session that was open
    // there and the role that `web` took there.
    let (ran, stderr) = open.query_and_close("SELECT 1");
    assert!(!ran, "the session in postgres kept running: {stderr}");
    assert!(!logs_in_as(&postgres, &port, "web", "postgres", &web));
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, ROLES_IN_POSTGRES).as_deref(),
        Ok("0")
    );
}

/// Counts the settings that login roles have for `postgres` alone.
const ROLES_IN_POSTGRES: &str = "SELECT count(*) FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase WHERE d.datname = 'postgres'";

/// The manifest section of the task `make`, which creates the database
/// `task_made` over a connection to `postgres` and prints its owner.
const MAKING_TASK: &str = "[tasks.make]\nargv = [\"psql\", \"-X\", \"-q\", \"-tA\", \"-v\", \"ON_ERROR_STOP=1\", \"-d\", \"postgres\", \"-c\", \"CREATE DATABASE task_made\", \"-c\", \"SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'task_made'\"]\ngate = false\nneeds = [\"db\"]\n";

/// Runs the task `make` of the workspace `name` and returns what it
/// printed.
fn made_by_task(setup: &Setup, name: &str) -> String {
    let output = setup
        .ungranted(&["run", "-w", name, "make"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_process_and_a_task_of_a_createdb_service_create_and_drop_databases_over_postgres_and_one_without_it_is_refused()
 {
    let Some(postgres) = postgres_directory("a_process_and_a_task_of_a_createdb_service") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-over";
    setup.workspace(name, &format!("{}{MAKING_TASK}", createdb_manifest(true)));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "AUDIT_URL");
    let over = |sql: &str| run_as(&postgres, &port, "web", "postgres", &web, sql);

    over("CREATE DATABASE db_test").unwrap();
    assert_eq!(
        database_owner(&postgres, &port, &web, "db_test"),
        "mxv-db-db"
    );
    over("DROP DATABASE db_test").unwrap();
    assert_eq!(database_owner(&postgres, &port, &web, "db_test"), "");
    // A task's database belongs to the same owner role, so a process of
    // the service drops it.
    assert_eq!(made_by_task(&setup, name), "mxv-db-db");
    over("DROP DATABASE task_made").unwrap();

    // `worker` needs `audit`, which leaves `createdb` out, and `web` drops
    // no database of another service and enters none.
    let refused = run_as(&postgres, &port, "worker", "postgres", &worker, "SELECT 1").unwrap_err();
    assert!(
        refused.contains("permission denied for database \"postgres\""),
        "{refused}"
    );
    let refused = over("DROP DATABASE audit").unwrap_err();
    assert!(refused.contains("must be owner"), "{refused}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
}

/// Asserts that `web` can write nothing in `postgres` and cannot read
/// mxv's own table there.
fn assert_postgres_holds_nothing_of_web(postgres: &Path, port: &str, web: &str) {
    for sql in [
        "CREATE TEMPORARY TABLE planted (x int)",
        "CREATE TABLE public.planted (x int)",
        "CREATE FUNCTION public.planted() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE SCHEMA planted",
        "SELECT lo_create(0)",
        "SELECT lo_creat(-1)",
        "SELECT lo_from_bytea(0, 'x')",
        "SELECT * FROM public.mxv_lost_roles",
        "CREATE DATABASE planted TEMPLATE postgres",
    ] {
        let refused = run_as(postgres, port, "web", "postgres", web, sql)
            .expect_err("web may only create and drop its own databases in postgres");
        assert!(refused.contains("permission denied"), "{sql}: {refused}");
    }
}

#[test]
fn a_createdb_role_can_do_nothing_in_postgres_but_create_and_drop_databases() {
    let Some(postgres) = postgres_directory("a_createdb_role_can_do_nothing_in_postgres") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-only";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    assert_postgres_holds_nothing_of_web(&postgres, &port, &web);
}

#[test]
fn a_cluster_provisioned_before_createdb_reached_postgres_gets_it_at_the_next_up_and_keeps_its_databases()
 {
    let Some(postgres) = postgres_directory("a_cluster_provisioned_before_createdb_reached") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-older";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "CREATE DATABASE db_made",
    )
    .unwrap();
    // The cluster as an older mxv left it, with the CREATE on `public` that
    // PostgreSQL 14 and older give to every role.
    let wrote = as_superuser(
        &setup,
        &postgres,
        name,
        &[
            "REVOKE CONNECT ON DATABASE postgres FROM web, \"mxv-task\";",
            "ALTER ROLE web IN DATABASE postgres RESET role;",
            "ALTER ROLE \"mxv-task\" IN DATABASE postgres RESET role;",
            "GRANT EXECUTE ON FUNCTION lo_create(oid), lo_creat(integer), lo_from_bytea(oid, bytea) TO PUBLIC;",
            AS_ON_POSTGRES_14[0],
            "SELECT datacl::text LIKE '%web=%' AS web_connects FROM pg_database WHERE datname = 'postgres';",
        ],
    );
    assert!(wrote.contains("web_connects = \"f\""), "{wrote}");

    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    run_as(
        &postgres,
        &port,
        "web",
        "postgres",
        &web,
        "DROP DATABASE db_made",
    )
    .unwrap();
    assert_postgres_holds_nothing_of_web(&postgres, &port, &web);
}

/// Adds the service `extra`, which no process needs, to the workspace
/// `name` of [`createdb_manifest`], so that `up` provisions again, and runs
/// `up`.
fn up_with_another_service(setup: &Setup, name: &str) -> (i32, Value) {
    let manifest = createdb_manifest(true);
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        format!("{manifest}[service.extra]\nkind = \"postgres\"\n"),
    )
    .unwrap();
    setup.json(&["up", "-w", name])
}

#[test]
fn a_login_that_holds_the_row_of_the_public_schema_of_postgres_cannot_stop_a_later_provisioning() {
    let Some(postgres) = postgres_directory("a_login_that_holds_the_row_of_the_public") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-held";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    // PostgreSQL warns that this grants nothing, and still writes the row,
    // which the open transaction then holds.
    let mut holder = Session::open(&postgres, &port, "web", "postgres", &web);
    holder.send("BEGIN;\nGRANT USAGE ON SCHEMA public TO web;\n");
    let held = "SELECT count(*) FROM pg_namespace WHERE nspname = 'public' AND xmin = pg_current_xact_id()::xid";
    assert_eq!(holder.query(held), "1");

    let (exit, document) = up_with_another_service(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(holder.query(held), "1");
    let (ran, stderr) = holder.query_and_close("COMMIT");
    assert!(ran, "the session in postgres ended: {stderr}");
}

#[test]
fn a_session_in_postgres_outlives_a_provisioning_that_leaves_its_role_createdb() {
    let Some(postgres) = postgres_directory("a_session_in_postgres_outlives") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-kept";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let mut open = Session::open(&postgres, &port, "web", "postgres", &web);

    let (exit, document) = up_with_another_service(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        open.query("SELECT count(*) FROM pg_database WHERE datname = 'extra'"),
        "1"
    );
    let (ran, stderr) = open.query_and_close("CREATE DATABASE db_test");
    assert!(ran, "the session in postgres ended: {stderr}");
}

#[test]
fn a_login_with_two_createdb_services_creates_databases_over_postgres_for_the_first_by_name() {
    let Some(postgres) = postgres_directory("a_login_with_two_createdb_services") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-createdb-two";
    let services = TWO_SERVICES.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\ncreatedb = true\n",
    );
    setup.workspace(
        name,
        &format!("{services}{}{MAKING_TASK}", saving_process("web", &["db"])),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    // A task may use `audit` and `db`, and `web` only `db`.
    assert_eq!(made_by_task(&setup, name), "mxv-db-audit");
    let over = |sql: &str| run_as(&postgres, &port, "web", "postgres", &web, sql);
    over("CREATE DATABASE web_made").unwrap();
    assert_eq!(
        database_owner(&postgres, &port, &web, "web_made"),
        "mxv-db-db"
    );
    let refused = over("DROP DATABASE task_made").unwrap_err();
    assert!(refused.contains("must be owner"), "{refused}");
}

/// The manifest sections of the task `again`, which drops the database `db`
/// of its own service over `postgres`, creates it again and makes the table
/// `by_task` there, and of the task `read`, which prints the rows of
/// `by_task` and `by_web`.
const RECREATING_TASKS: &str = r#"[tasks.again]
argv = ["sh", "-c", "psql -X -q -v ON_ERROR_STOP=1 -d postgres -c 'DROP DATABASE db' -c 'CREATE DATABASE db' && psql -X -q -v ON_ERROR_STOP=1 -c 'CREATE TABLE by_task AS SELECT 7 AS id'"]
gate = false
needs = ["db"]

[tasks.read]
argv = ["psql", "-X", "-q", "-tA", "-v", "ON_ERROR_STOP=1", "-c", "SELECT id FROM by_task", "-c", "SELECT id FROM by_web"]
gate = false
needs = ["db"]
"#;

/// Runs `mxv run` with `args`, and returns its exit code and what it printed
/// on standard output.
fn run_task(setup: &Setup, args: &[&str]) -> (Option<i32>, String) {
    let output = setup
        .ungranted(&[&["run"][..], args].concat())
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).trim().to_owned(),
    )
}

/// Returns a setup whose workspace `name` ran, and whose task `again` then
/// created `db` again, where `web` made the table `by_web`, with the port of
/// the cluster and the password of `web`.
fn recreated_by_a_task(postgres: &Path, name: &str) -> (Setup, String, String) {
    let setup = Setup::new(postgres);
    setup.workspace(
        name,
        &format!("{}{RECREATING_TASKS}", createdb_manifest(true)),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    assert_eq!(run_task(&setup, &["-w", name, "again"]).0, Some(0));
    let as_web = |sql: &str| run_as(postgres, &port, "web", "db", &web, sql);
    as_web("CREATE TABLE by_web AS SELECT 8 AS id").unwrap();
    // The tables belong to the logins that made them.
    let refused = as_web("SELECT id FROM by_task").unwrap_err();
    assert!(refused.contains("permission denied"), "{refused}");
    (setup, port, web)
}

/// Drops the database `db` of the cluster on `port` and creates it again, as
/// `web` over `postgres`.
fn recreate_as_web(postgres: &Path, port: &str, web: &str) {
    for sql in ["DROP DATABASE db", "CREATE DATABASE db"] {
        run_as(postgres, port, "web", "postgres", web, sql).unwrap();
    }
}

/// The query of the owner of the table `by_web`.
const OWNER_OF_BY_WEB: &str =
    "SELECT tableowner FROM pg_catalog.pg_tables WHERE tablename = 'by_web'";

#[test]
fn up_repairs_the_database_that_a_task_dropped_and_created_again_and_the_next_up_provisions_nothing()
 {
    let Some(postgres) = postgres_directory("up_repairs_the_database_that_a_task") else {
        return;
    };
    let name = "mxvtest-pg-again-up";
    let (setup, port, web) = recreated_by_a_task(&postgres, name);

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 0, "{document}");
    let as_web = |sql: &str| run_as(&postgres, &port, "web", "db", &web, sql);
    assert_eq!(as_web("SELECT id FROM by_task").as_deref(), Ok("7"));
    assert_eq!(as_web("SELECT id FROM by_web").as_deref(), Ok("8"));
    let read = run_task(&setup, &["-w", name, "read"]);
    assert_eq!(read, (Some(0), "7\n8".to_owned()));
    // A provisioning ends each session in a database that the app created,
    // so this one outlives an `up` that runs none.
    as_web("CREATE DATABASE db_test").unwrap();
    let mut open = Session::open(&postgres, &port, "web", "db_test", &web);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(open.query("SELECT 1"), "1");
    let (ran, stderr) = open.query_and_close("SELECT 1");
    assert!(ran, "the second up provisioned again: {stderr}");
}

#[test]
fn run_repairs_the_database_that_a_task_dropped_and_created_again_unless_it_starts_no_services() {
    let Some(postgres) = postgres_directory("run_repairs_the_database_that_a_task") else {
        return;
    };
    let name = "mxvtest-pg-again-run";
    let (setup, port, web) = recreated_by_a_task(&postgres, name);
    let (exit, _) = run_task(&setup, &["--no-services", "-w", name, "read"]);
    assert_ne!(exit, Some(0), "--no-services repaired the database");

    let read = run_task(&setup, &["-w", name, "read"]);

    assert_eq!(read, (Some(0), "7\n8".to_owned()));
    let by_task = run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "SELECT id FROM by_task",
    );
    assert_eq!(by_task.as_deref(), Ok("7"));
}

#[test]
fn up_creates_the_extension_in_a_database_that_the_app_created_again() {
    let Some(postgres) = vector_directory("up_creates_the_extension_in_a_database") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-again-vector";
    let manifest = vector_manifest(true, "").replace("extensions", "createdb = true\nextensions");
    setup.workspace(name, &manifest);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, password) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    recreate_as_web(&postgres, &port, &password);
    let web = as_web(&setup, &postgres, name);
    assert_eq!(web(VECTOR).as_deref(), Ok(""));

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
}

#[test]
fn a_repair_ends_the_session_of_the_bare_login_and_a_later_provisioning_ends_none() {
    let Some(postgres) = postgres_directory("a_repair_ends_the_session_of_the_bare_login") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-again-session";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    recreate_as_web(&postgres, &port, &web);
    let mut bare = Session::open(&postgres, &port, "web", "db", &web);
    assert_eq!(bare.query("SELECT current_user"), "web");

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 0, "{document}");
    let (ran, stderr) = bare.query_and_close("SELECT 1");
    assert!(!ran, "the session of the bare login kept running: {stderr}");
    let mut owner = Session::open(&postgres, &port, "web", "db", &web);
    assert_eq!(owner.query("SELECT current_user"), "mxv-db-db");
    let (exit, document) = up_with_another_service(&setup, name);
    assert_eq!(exit, 0, "{document}");
    let (ran, stderr) = owner.query_and_close("SELECT 1");
    assert!(ran, "a run without a repair ended the session: {stderr}");
}

#[test]
fn up_repairs_a_database_on_which_the_app_set_a_role_and_read_only() {
    let Some(postgres) = postgres_directory("up_repairs_a_database_on_which_the_app") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-again-settings";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, password) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    recreate_as_web(&postgres, &port, &password);
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE by_web (id int)").unwrap();
    assert_eq!(web(OWNER_OF_BY_WEB).as_deref(), Ok("web"));
    for setting in [
        "role = 'mxv-db-db'",
        "search_path = 'nowhere'",
        "default_transaction_read_only = on",
    ] {
        web(&format!("ALTER DATABASE db SET {setting}")).unwrap();
    }

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(OWNER_OF_BY_WEB).as_deref(), Ok("mxv-db-db"));
}

/// Fills `bin` with the PostgreSQL of `postgres`, whose `psql` runs the shell
/// line `before` first.
fn psql_after(postgres: &Path, bin: &Path, before: &str) {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    for program in ["postgres", "initdb"] {
        symlink(postgres.join(program), bin.join(program)).unwrap();
    }
    let psql = bin.join("psql");
    let real = postgres.join("psql");
    let script = format!("#!/bin/sh\n{before}\nexec '{}' \"$@\"\n", real.display());
    fs::write(&psql, script).unwrap();
    fs::set_permissions(&psql, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn up_asks_a_running_server_for_a_recreated_database_and_asks_none_after_down() {
    let Some(postgres) = postgres_directory("up_asks_a_running_server") else {
        return;
    };
    // psql notes each question for a database whose logins lack a role
    // setting.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let asked = bin.path().join("asked");
    let before = format!(
        "case \"$*\" in *pg_db_role_setting*) echo asked >> '{}';; esac",
        asked.display()
    );
    psql_after(&postgres, bin.path(), &before);
    let setup = Setup::new(bin.path());
    let name = "mxvtest-pg-again-asked";
    setup.workspace(name, &createdb_manifest(true));
    let up = || {
        let (exit, document) = setup.json(&["up", "-w", name]);
        assert_eq!(exit, 0, "{document}");
    };
    up();
    assert!(!asked.exists(), "the first up asked before a server ran");
    up();
    assert!(asked.exists(), "up did not ask the running server");
    fs::remove_file(&asked).unwrap();

    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    up();

    assert!(!asked.exists(), "up asked while no server ran");
}

#[test]
fn a_repair_that_ends_before_the_tables_change_owner_is_finished_by_the_next_up() {
    let Some(postgres) = postgres_directory("a_repair_that_ends_before_the_tables") else {
        return;
    };
    // While the file `dies` exists, psql runs the provisioning's lines before
    // the first `REASSIGN` and then fails. It answers mxv's questions, which
    // come with `-c`, as before.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let dies = bin.path().join("dies");
    let before = format!(
        "case \"$*\" in *' -f -') if [ -e '{dies}' ]; then /usr/bin/sed '/^REASSIGN/,$d' | '{real}' \"$@\"; exit 9; fi;; esac",
        dies = dies.display(),
        real = postgres.join("psql").display()
    );
    psql_after(&postgres, bin.path(), &before);
    let setup = Setup::new(bin.path());
    let name = "mxvtest-pg-again-dies";
    setup.workspace(name, &createdb_manifest(true));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, password) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    recreate_as_web(&postgres, &port, &password);
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE by_web (id int)").unwrap();
    fs::write(&dies, "").unwrap();

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-provision");
    // The roles are set, so the database no longer shows the sign.
    assert_eq!(web("SELECT current_user").as_deref(), Ok("mxv-db-db"));
    assert_eq!(web(OWNER_OF_BY_WEB).as_deref(), Ok("web"));
    fs::remove_file(&dies).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(OWNER_OF_BY_WEB).as_deref(), Ok("mxv-db-db"));
}

#[test]
fn a_dropped_need_loses_the_direct_grants_made_under_it_and_a_kept_need_keeps_access() {
    let Some(postgres) = postgres_directory("a_dropped_need_loses_the_direct_grants") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-direct";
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
    // In each database, `web` takes the owner's role, grants itself
    // CONNECT directly and makes a table it may read. In `audit` it also
    // takes a grant option and passes CONNECT on to `worker` as itself.
    let grants = |database: &str, extra: &str| {
        format!(
            "GRANT CONNECT ON DATABASE {database} TO web WITH GRANT OPTION; CREATE TABLE kept (x int); GRANT SELECT ON kept TO web;{extra}"
        )
    };
    run_as(&postgres, &port, "web", "db", &web, &grants("db", "")).unwrap();
    run_as(
        &postgres,
        &port,
        "web",
        "audit",
        &web,
        &grants(
            "audit",
            " SET ROLE web; GRANT CONNECT ON DATABASE audit TO worker; GRANT CONNECT ON DATABASE audit TO PUBLIC;",
        ),
    )
    .unwrap();
    assert!(logs_in_as(&postgres, &port, "worker", "audit", &worker));

    // `web` no longer needs `audit`: its direct grant there goes, and with
    // it the grant it passed on to `worker`. Its direct grant in `db`,
    // which it still needs, stays.
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", &["db"]),
            saving_process("worker", &["db"])
        ),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(!logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
    let read = "SET ROLE web; SELECT count(*) FROM kept";
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, read).as_deref(),
        Ok("0")
    );
    let direct = "SELECT count(*) > 0 FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = 'db' AND a.grantee = 'web'::regrole";
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, direct).as_deref(),
        Ok("t")
    );
}

/// A `psql` session that stays open across other commands, and writes each
/// query's result to a file of its own so that the test can wait for it.
struct Session {
    #[expect(
        clippy::disallowed_types,
        reason = "the test keeps psql's session open across `up` and writes to it while it runs, which the snapshot harness cannot do"
    )]
    child: std::process::Child,
    dir: TempDir,
    queries: u32,
}

impl Session {
    /// Opens a session as `role` with `password` in `database` of the
    /// server on `port`, and waits until it has run a query.
    fn open(postgres: &Path, port: &str, role: &str, database: &str, password: &str) -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let child = std::process::Command::new(postgres.join("psql"))
            .args(["-X", "-q", "-tA", "-v", "ON_ERROR_STOP=1"])
            .env_clear()
            .env("PATH", PATH)
            .env("PGHOST", "127.0.0.1")
            .env("PGPORT", port)
            .env("PGDATABASE", database)
            .env("PGUSER", role)
            .env("PGPASSWORD", password)
            .env("PGCONNECT_TIMEOUT", "10")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut session = Self {
            child,
            dir,
            queries: 0,
        };
        assert_eq!(session.query("SELECT 1"), "1", "the session did not start");
        session
    }

    fn send(&mut self, line: &str) {
        let input = self.child.stdin.as_mut().unwrap();
        input.write_all(line.as_bytes()).unwrap();
        input.flush().unwrap();
    }

    /// Runs `sql`, one statement without its semicolon whose result is not
    /// empty, and returns what it printed once it has.
    fn query(&mut self, sql: &str) -> String {
        self.queries += 1;
        let file = self.dir.path().join(format!("query-{}", self.queries));
        self.send(&format!("{sql} \\g {}\n", file.display()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if let Ok(text) = fs::read_to_string(&file)
                && !text.trim().is_empty()
            {
                return text.trim().to_owned();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the session did not answer {sql}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Runs `sql`, ends the input and reports whether `psql` exited 0. A
    /// `psql` that already exited, because the server ended its session
    /// while it waited for a statement, does not read `sql`.
    fn query_and_close(mut self, sql: &str) -> (bool, String) {
        if let Some(input) = self.child.stdin.as_mut() {
            let _ = input.write_all(format!("{sql};\n").as_bytes());
        }
        drop(self.child.stdin.take());
        let output = self.child.wait_with_output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

#[test]
fn every_session_of_a_role_that_lost_access_ends_at_up_and_a_role_that_lost_nothing_keeps_its_session()
 {
    let Some(postgres) = postgres_directory("every_session_of_a_role_that_lost_access") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-sessions";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    // `web` holds a session in `audit`, and one in `db`, which it keeps,
    // that has taken the role of `audit`'s owner.
    let lost = Session::open(&postgres, &port, "web", "audit", &web);
    let mut held = Session::open(&postgres, &port, "web", "db", &web);
    held.send("SET ROLE \"mxv-db-audit\";\n");
    assert_eq!(held.query("SELECT current_user"), "mxv-db-audit");
    // `worker`, whose needs do not change, holds a session in `db`.
    let mut kept = Session::open(&postgres, &port, "worker", "db", &worker);

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (ran, stderr) = lost.query_and_close("SELECT 1");
    assert!(!ran, "the session in audit kept running: {stderr}");
    // Every session that `up` ended had exited, so it counted none as
    // still running.
    let logs = setup
        .command(&["logs", "-w", name, "mxv-provision"])
        .output()
        .unwrap();
    let logs = String::from_utf8_lossy(&logs.stdout);
    assert!(!logs.contains("had not exited"), "{logs}");
    // The session that held `audit`'s owner ended, so it cannot give
    // `web` its access back.
    let (ran, stderr) = held.query_and_close("GRANT CONNECT, TEMPORARY ON DATABASE audit TO web");
    assert!(!ran, "the session in db kept running: {stderr}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    // `worker`'s session runs on as `db`'s owner, and can still write there.
    assert_eq!(kept.query("SELECT current_user"), "mxv-db-db");
    kept.send("CREATE TABLE kept_by_worker (x int);\n");
    assert_eq!(kept.query("SELECT count(*) FROM kept_by_worker"), "0");
    let (ran, stderr) = kept.query_and_close("SELECT 1");
    assert!(ran, "the session of worker ended: {stderr}");
}

#[test]
fn a_kept_need_loses_what_it_passed_on_and_keeps_its_own_access() {
    let Some(postgres) = postgres_directory("a_kept_need_loses_what_it_passed_on") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-passed-on";
    let processes = |extra: &str| {
        format!(
            "{TWO_SERVICES}{}{}{extra}",
            saving_process("web", &["db", "audit"]),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    // As `audit`'s owner, `web` grants CONNECT on `audit` to `db`'s owner,
    // whose member `worker` is, and to itself with a grant option, with
    // which it passes CONNECT on to `worker` and to PUBLIC as itself.
    run_as(
        &postgres,
        &port,
        "web",
        "audit",
        &web,
        "GRANT CONNECT ON DATABASE audit TO \"mxv-db-db\"; GRANT CONNECT ON DATABASE audit TO web WITH GRANT OPTION; SET ROLE web; GRANT CONNECT ON DATABASE audit TO worker; GRANT CONNECT ON DATABASE audit TO PUBLIC;",
    )
    .unwrap();
    let grantees = "SELECT string_agg(DISTINCT a.grantee::regrole::text, ',' ORDER BY a.grantee::regrole::text) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = 'audit' AND a.privilege_type = 'CONNECT' AND a.grantee <> 0";
    assert_eq!(
        run_as(&postgres, &port, "web", "audit", &web, grantees).as_deref(),
        Ok("\"mxv-db-audit\",\"mxv-db-db\",web,worker")
    );
    let public = "SELECT count(*) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = 'audit' AND a.grantee = 0";
    assert_eq!(
        run_as(&postgres, &port, "web", "audit", &web, public).as_deref(),
        Ok("1")
    );

    // A new process changes the roles, so `up` provisions again, and no
    // need of `web` or `worker` changes.
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        processes(&saving_process("cron", &["db"])),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
    assert!(logs_in_as(&postgres, &port, "web", "audit", &web));
    // `web` keeps its own CONNECT, without the grant option, and nothing
    // it granted remains.
    assert_eq!(
        run_as(&postgres, &port, "web", "audit", &web, grantees).as_deref(),
        Ok("\"mxv-db-audit\",web")
    );
    assert_eq!(
        run_as(&postgres, &port, "web", "audit", &web, public).as_deref(),
        Ok("0")
    );
    let option = "SELECT bool_or(a.is_grantable) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = 'audit' AND a.grantee = 'web'::regrole";
    assert_eq!(
        run_as(&postgres, &port, "web", "audit", &web, option).as_deref(),
        Ok("f")
    );
}

#[test]
fn a_grant_option_cycle_and_a_grant_whose_grantor_lost_its_option_are_revoked_and_up_succeeds() {
    let Some(postgres) = postgres_directory("a_grant_option_cycle") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-cycle";
    let processes = |web: &[&str], extra: &str| {
        format!(
            "{TWO_SERVICES}{}{}{extra}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"], ""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    // In `audit`, `web` passes CONNECT with a grant option to `worker`,
    // which passes it back: web=c*/owner, worker=c*/web, web=c/worker.
    // Through its membership of `db`'s owner it also builds a cycle of
    // grant options: "mxv-db-db"=c*/web and web=c*/"mxv-db-db".
    run_as(
        &postgres,
        &port,
        "web",
        "audit",
        &web,
        "GRANT CONNECT ON DATABASE audit TO web WITH GRANT OPTION; SET ROLE web; GRANT CONNECT ON DATABASE audit TO worker WITH GRANT OPTION; GRANT CONNECT ON DATABASE audit TO \"mxv-db-db\" WITH GRANT OPTION; SET ROLE \"mxv-db-db\"; GRANT CONNECT ON DATABASE audit TO web WITH GRANT OPTION;",
    )
    .unwrap();
    run_as(
        &postgres,
        &port,
        "worker",
        "audit",
        &worker,
        "GRANT CONNECT ON DATABASE audit TO web;",
    )
    .unwrap();
    // In `db`, `web` passes TEMPORARY on to PUBLIC and then loses its own
    // grant option, which PostgreSQL does not cascade while `web` is a
    // member of the owner, so PUBLIC=T/web stays.
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "GRANT TEMPORARY ON DATABASE db TO web WITH GRANT OPTION; SET ROLE web; GRANT TEMPORARY ON DATABASE db TO PUBLIC; RESET ROLE; REVOKE GRANT OPTION FOR TEMPORARY ON DATABASE db FROM web CASCADE;",
    )
    .unwrap();
    let passed_on = |database: &str| {
        format!(
            "SELECT count(*) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = '{database}' AND a.grantor <> d.datdba"
        )
    };
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, &passed_on("db")).as_deref(),
        Ok("1")
    );

    // A new process makes `up` provision again; no need of `web` or
    // `worker` changes.
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        processes(&["db", "audit"], &saving_process("cron", &["db"])),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
    assert!(logs_in_as(&postgres, &port, "web", "audit", &web));
    for database in ["db", "audit"] {
        assert_eq!(
            run_as(&postgres, &port, "web", "db", &web, &passed_on(database)).as_deref(),
            Ok("0"),
            "{database}"
        );
    }

    // `web` passes CONNECT on `audit` to `worker` and loses its own grant
    // option, and then loses its need for `audit`: the `up` succeeds and
    // neither reaches `audit`.
    run_as(
        &postgres,
        &port,
        "web",
        "audit",
        &web,
        "GRANT CONNECT ON DATABASE audit TO web WITH GRANT OPTION; SET ROLE web; GRANT CONNECT ON DATABASE audit TO worker; RESET ROLE; REVOKE GRANT OPTION FOR CONNECT ON DATABASE audit FROM web CASCADE;",
    )
    .unwrap();
    assert!(logs_in_as(&postgres, &port, "worker", "audit", &worker));
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        processes(&["db"], &saving_process("cron", &["db"])),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
}

#[test]
fn a_session_holding_an_uncommitted_grant_cannot_stop_the_revocation_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_session_holding_an_uncommitted_grant") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-blocker";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    // `web`, which is about to lose `audit`, and `worker`, which keeps
    // `db`, each hold a transaction with an uncommitted grant on a
    // database, which locks that database's row.
    let mut lost = Session::open(&postgres, &port, "web", "audit", &web);
    lost.send("BEGIN;\nGRANT CONNECT ON DATABASE audit TO web;\n");
    assert_eq!(lost.query("SELECT 1"), "1");
    let mut kept = Session::open(&postgres, &port, "worker", "db", &worker);
    kept.send("BEGIN;\nGRANT TEMPORARY ON DATABASE db TO \"mxv-db-db\";\n");
    assert_eq!(kept.query("SELECT 1"), "1");
    let mut idle = Session::open(&postgres, &port, "worker", "db", &worker);

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    let (ran, stderr) = lost.query_and_close("COMMIT");
    assert!(!ran, "the session of web kept running: {stderr}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    let (ran, stderr) = kept.query_and_close("COMMIT");
    assert!(!ran, "the session holding a grant kept running: {stderr}");
    // `worker`'s idle session holds no write and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
    assert!(logs_in_as(&postgres, &port, "worker", "db", &worker));
}

/// Sessions that one role opens again and again while a test runs: each
/// runs `commands` with `psql` and holds what they lock until the server
/// ends the session or the test stops it, and the next opens at once.
struct Retakers {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    threads: Vec<std::thread::JoinHandle<u32>>,
}

impl Retakers {
    /// Starts `count` loops that each open sessions as `role` with
    /// `password` in `database` of the server on `port`.
    fn start(
        postgres: &Path,
        port: &str,
        login: (&str, &str, &str),
        commands: &[&str],
        count: usize,
    ) -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (role, database, password) = login;
        let threads = (0..count)
            .map(|_| {
                let stop = std::sync::Arc::clone(&stop);
                let mut command = std::process::Command::new(postgres.join("psql"));
                command
                    .arg("-X")
                    .args(commands.iter().flat_map(|sql| ["-c", sql]))
                    .env_clear()
                    .env("PATH", PATH)
                    .env("PGHOST", "127.0.0.1")
                    .env("PGPORT", port)
                    .env("PGDATABASE", database)
                    .env("PGUSER", role)
                    .env("PGPASSWORD", password)
                    .env("PGCONNECT_TIMEOUT", "10")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                std::thread::spawn(move || Self::retake(&mut command, &stop))
            })
            .collect();
        // Let each loop open its first session and take its lock.
        std::thread::sleep(std::time::Duration::from_secs(1));
        Self { stop, threads }
    }

    /// Runs `command` again each time it ends, until `stop` is set, and
    /// returns how many sessions it opened.
    fn retake(command: &mut std::process::Command, stop: &std::sync::atomic::AtomicBool) -> u32 {
        let mut opened = 0;
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            let mut child = command.spawn().unwrap();
            opened += 1;
            while child.try_wait().unwrap().is_none() {
                if stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        opened
    }

    /// Stops every loop and returns how many sessions they opened.
    fn stop(self) -> u32 {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum()
    }
}

#[test]
fn a_role_that_reconnects_and_locks_a_database_row_again_cannot_stop_the_revocation_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_role_that_reconnects_and_locks_a_database_row")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-retake-db";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let mut idle = Session::open(&postgres, &port, "worker", "db", &worker);
    // `web`, which is about to lose `audit`, opens sessions in `db` again
    // and again, takes the role of `audit`'s owner and holds an
    // uncommitted grant, which locks `audit`'s row of `pg_database`.
    let retakers = Retakers::start(
        &postgres,
        &port,
        ("web", "db", &web),
        &[
            "SET ROLE \"mxv-db-audit\"",
            "BEGIN; GRANT CONNECT ON DATABASE audit TO web; SELECT pg_sleep(30)",
        ],
        3,
    );

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    let opened = retakers.stop();
    assert_eq!(exit, 0, "{document}");
    assert!(opened > 3, "web opened no session after the first {opened}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    // `worker`'s idle session holds no lock and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
}

#[test]
fn a_role_that_reconnects_and_locks_its_own_role_row_again_cannot_keep_its_login_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_role_that_reconnects_and_locks_its_own_role_row")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-retake-role";
    let processes = |extra: &str| {
        format!(
            "{TWO_SERVICES}{}{extra}",
            saving_process("web", &["db", "audit"])
        )
    };
    setup.workspace(name, &processes(&saving_process("worker", &["db"])));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let mut idle = Session::open(&postgres, &port, "web", "db", &web);
    // `worker`, which is about to need no postgres service, opens sessions
    // again and again and holds an uncommitted change of its own password,
    // which locks its row of `pg_authid`.
    let alter = format!("BEGIN; ALTER ROLE worker PASSWORD '{worker}'; SELECT pg_sleep(30)");
    let retakers = Retakers::start(&postgres, &port, ("worker", "db", &worker), &[&alter], 8);

    fs::write(setup.checkout(name).join("mxv.toml"), processes("")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    let opened = retakers.stop();
    assert_eq!(exit, 0, "{document}");
    assert!(
        opened > 3,
        "worker opened no session after the first {opened}"
    );
    assert!(!logs_in_as(&postgres, &port, "worker", "db", &worker));
    // `web`'s idle session holds no lock and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
    assert!(logs_in_as(&postgres, &port, "web", "audit", &web));
}

/// A superuser that a test adds to a workspace's cluster, and its
/// password. No termination of the provisioning selects its sessions.
const HOLDER: &str = "mxvtest-holder";
const HOLDER_PASSWORD: &str = "holder-password";

/// Adds [`HOLDER`] to the cluster of the workspace `name` and starts the
/// workspace again.
fn add_holder(setup: &Setup, postgres: &Path, name: &str) {
    as_superuser(
        setup,
        postgres,
        name,
        &[&format!(
            "CREATE ROLE \"{HOLDER}\" SUPERUSER LOGIN PASSWORD '{HOLDER_PASSWORD}';"
        )],
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
}

/// Waits until the provisioning's session in the `postgres` database of
/// the server on `port` waits for a lock.
fn wait_for_provisioning_to_wait(postgres: &Path, port: &str) {
    let waiting = "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid WHERE NOT l.granted AND a.usename = 'mxv-admin' AND a.datname = 'postgres'";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while run_as(postgres, port, HOLDER, "postgres", HOLDER_PASSWORD, waiting).as_deref() != Ok("1")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the provisioning never waited for a lock"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Starts `up` of the workspace `name` of `setup` with `web` needing only
/// `db`, while a session of [`HOLDER`], which no termination selects, holds
/// an uncommitted grant on `db` through the first try of the locking step:
/// it stands in for a session that took `db`'s row in the moment between
/// the step's termination and its first change. Once the step waits, `late`
/// runs with the server's port, and then the holder's session ends its
/// transaction with `end`. Returns `up`'s exit code and document.
fn up_while_a_superuser_holds_db(
    setup: &Setup,
    postgres: &Path,
    name: &str,
    end: &str,
    late: impl FnOnce(&str),
) -> (i32, Value) {
    let (port, _) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let mut holder = Session::open(postgres, &port, HOLDER, "db", HOLDER_PASSWORD);
    holder.send("BEGIN;\nGRANT CONNECT ON DATABASE db TO \"mxv-db-db\";\n");
    assert_eq!(holder.query("SELECT 1"), "1");
    let manifest = format!(
        "{TWO_SERVICES}{}{}",
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    fs::write(setup.checkout(name).join("mxv.toml"), manifest).unwrap();
    std::thread::scope(|scope| {
        let up = scope.spawn(|| setup.json(&["up", "-w", name]));
        wait_for_provisioning_to_wait(postgres, &port);
        late(&port);
        holder.send(&format!("{end};\n"));
        up.join().unwrap()
    })
}

#[test]
fn a_session_that_logs_in_after_the_first_try_and_takes_a_database_row_is_ended_by_a_later_try_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_session_that_logs_in_after_the_first_try") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-late";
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
    add_holder(&setup, &postgres, name);
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let mut idle = Session::open(&postgres, &port, "worker", "db", &worker);
    let mut joined = None;
    let (exit, document) =
        up_while_a_superuser_holds_db(&setup, &postgres, name, "ROLLBACK", |port| {
            // `worker` logs in only after the first try read the sessions,
            // and queues for `db`'s row, which it would hold from then on.
            let mut late = Session::open(&postgres, port, "worker", "db", &worker);
            late.send("BEGIN;\nGRANT CONNECT ON DATABASE db TO worker;\n");
            // Let the first try's lock wait run out with `late` queued.
            std::thread::sleep(std::time::Duration::from_millis(1_500));
            joined = Some(late);
        });
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    let (ran, stderr) = joined.unwrap().query_and_close("COMMIT");
    assert!(
        !ran,
        "the session that logged in late kept running: {stderr}"
    );
    // `worker`'s idle session holds no lock and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
}

#[test]
fn a_change_of_a_database_row_committed_while_the_locking_step_waits_for_it_cannot_stop_the_revocation_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_change_of_a_database_row_committed_while") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-commit";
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
    add_holder(&setup, &postgres, name);
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let mut idle = Session::open(&postgres, &port, "worker", "db", &worker);
    // The holder commits its change of `db`'s row while the step waits for
    // it, which PostgreSQL reports to the step as a row changed under it.
    let (exit, document) = up_while_a_superuser_holds_db(&setup, &postgres, name, "COMMIT", |_| {});
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    // `worker`'s idle session holds no lock and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
}

/// Waits until a session in the server on `port` waits for a lock of the
/// catalog `pg_ts_config`.
fn wait_for_a_text_search_lock_wait(postgres: &Path, port: &str) {
    let waiting =
        "SELECT count(*) FROM pg_locks WHERE NOT granted AND relation = 'pg_ts_config'::regclass";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while run_as(postgres, port, HOLDER, "postgres", HOLDER_PASSWORD, waiting).as_deref() != Ok("1")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "no login waited for pg_ts_config"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn a_login_still_starting_when_up_runs_cannot_finish_into_the_database_its_role_lost_and_an_idle_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("a_login_still_starting_when_up_runs") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-starting";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    add_holder(&setup, &postgres, name);
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let mut idle = Session::open(&postgres, &port, "worker", "db", &worker);
    // `web` gives itself a setting that each of its logins applies after
    // its CONNECT check by looking up a text search configuration. Before
    // PostgreSQL 18 a login is missing from pg_stat_activity until it has
    // applied its settings, and a role can make that take seconds, such as
    // with a long list of tablespaces. Here the holder's lock of
    // pg_ts_config in `audit` keeps the login of `web` to `audit` at that
    // point until `up` has run.
    run_as(
        &postgres,
        &port,
        "web",
        "db",
        &web,
        "SET ROLE NONE; ALTER ROLE web SET default_text_search_config = 'pg_catalog.english'",
    )
    .unwrap();
    let mut holder = Session::open(&postgres, &port, HOLDER, "audit", HOLDER_PASSWORD);
    holder.send("BEGIN;\nLOCK TABLE pg_catalog.pg_ts_config IN ACCESS EXCLUSIVE MODE;\n");
    assert_eq!(holder.query("SELECT 1"), "1");
    std::thread::scope(|scope| {
        let starting = scope.spawn(|| {
            run_as(
                &postgres,
                &port,
                "web",
                "audit",
                &web,
                "SELECT current_user",
            )
        });
        wait_for_a_text_search_lock_wait(&postgres, &port);
        fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
        let (exit, document) = setup.json(&["up", "-w", name]);
        holder.send("ROLLBACK;\n");
        assert_eq!(exit, 0, "{document}");
        let finished = starting.join().unwrap();
        assert!(
            finished.is_err(),
            "the login of web finished into audit: {finished:?}"
        );
    });
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    // `worker`'s idle session had finished starting and runs on.
    assert_eq!(idle.query("SELECT current_user"), "mxv-db-db");
}

#[test]
fn sessions_whose_exit_a_paired_role_holds_up_cannot_make_up_fail_and_up_counts_them_and_the_paired_session_keeps_running()
 {
    let Some(postgres) = postgres_directory("sessions_whose_exit_a_paired_role_holds_up") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-slow-exit";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    add_holder(&setup, &postgres, name);
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    let (children, mut locker) = sessions_slow_to_exit(&postgres, &port, &web, &worker);

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    // The table of lost roles keeps `web`, so the next run ends its
    // sessions again.
    assert_eq!(lost_roles(&postgres, &port), "web");
    let logs = setup
        .command(&["logs", "-w", name, "mxv-provision"])
        .output()
        .unwrap();
    let logs = String::from_utf8_lossy(&logs.stdout);
    assert!(
        logs.contains("8 sessions that provisioning ended had not exited"),
        "{logs}"
    );
    // `worker`'s session holds no catalog lock and runs on; once it lets
    // `parent` go, the sessions of `web` finish exiting.
    assert_eq!(locker.query("SELECT current_user"), "mxv-db-db");
    let (ran, stderr) = locker.query_and_close("COMMIT");
    assert!(ran, "the session of worker ended: {stderr}");
    for child in children {
        let (ran, stderr) = child.query_and_close("SELECT 1");
        assert!(!ran, "a session of web kept running: {stderr}");
    }
    // With every session of `web` gone, the next run empties the table.
    // Provisioning runs only when the databases or roles change, so a new
    // process starts it.
    let manifest = format!(
        "{}{}",
        processes(&["db"]),
        saving_process("api", &["audit"])
    );
    fs::write(setup.checkout(name).join("mxv.toml"), manifest).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(lost_roles(&postgres, &port), "");
}

/// Returns the login roles that the table of lost roles in the server on
/// `port` holds, in order and each once, joined by commas, as
/// [`HOLDER`] reads them.
fn lost_roles(postgres: &Path, port: &str) -> String {
    run_as(
        postgres,
        port,
        HOLDER,
        "postgres",
        HOLDER_PASSWORD,
        "SELECT string_agg(DISTINCT rolname, ',' ORDER BY rolname) FROM public.mxv_lost_roles",
    )
    .unwrap()
}

/// Gives `web`, which logs in with the password `web`, 8 sessions in `db`
/// of the server on `port` that each have a temporary child of a table
/// `parent`, and returns them with a session of `worker` that holds a lock
/// of `parent`. A session drops its temporary tables as it exits, which
/// waits for that lock, since LOCK TABLE locks every child too, so the
/// sessions of `web` cannot finish exiting until the session of `worker`
/// ends its transaction.
fn sessions_slow_to_exit(
    postgres: &Path,
    port: &str,
    web: &str,
    worker: &str,
) -> (Vec<Session>, Session) {
    run_as(
        postgres,
        port,
        "web",
        "db",
        web,
        "CREATE TABLE parent (i int)",
    )
    .unwrap();
    let children: Vec<Session> = (0..8)
        .map(|_| {
            let mut child = Session::open(postgres, port, "web", "db", web);
            child.send("CREATE TEMPORARY TABLE c () INHERITS (parent);\n");
            assert_eq!(child.query("SELECT count(*) FROM c"), "0");
            child
        })
        .collect();
    let mut locker = Session::open(postgres, port, "worker", "db", worker);
    locker.send("BEGIN;\nLOCK TABLE parent IN ACCESS SHARE MODE;\n");
    assert_eq!(locker.query("SELECT 1"), "1");
    (children, locker)
}

/// Returns the `xmin` of the row of `db` in `pg_database` of the server on
/// `port`, as [`HOLDER`] reads it: each transaction that changes the row
/// gives it a new one once it commits. A login that is still starting when
/// provisioning lists the sessions to end fails, as every such login does.
fn db_row_version(postgres: &Path, port: &str) -> Result<String, String> {
    run_as(
        postgres,
        port,
        HOLDER,
        "postgres",
        HOLDER_PASSWORD,
        "SELECT xmin FROM pg_database WHERE datname = 'db'",
    )
}

#[test]
fn a_change_of_a_database_row_committed_while_the_set_up_of_that_database_waits_for_it_cannot_make_up_fail()
 {
    let Some(postgres) =
        postgres_directory("a_change_of_a_database_row_committed_while_the_set_up")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-set-up-commit";
    let processes = |web: &[&str]| {
        format!(
            "{TWO_SERVICES}{}{}",
            saving_process("web", web),
            saving_process("worker", &["db"])
        )
    };
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    add_holder(&setup, &postgres, name);
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "DB_URL");
    // The sessions of `web` that are slow to exit hold the run in its last
    // wait for them for 5 seconds after the revocation has committed. In
    // that time the holder takes `db`'s row, and it commits its change
    // while the step that sets up `db` waits for the row.
    let (children, locker) = sessions_slow_to_exit(&postgres, &port, &web, &worker);
    let before = db_row_version(&postgres, &port).unwrap();
    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = std::thread::scope(|scope| {
        let up = scope.spawn(|| setup.json(&["up", "-w", name]));
        // Each of the revocation's two transactions changes `db`'s row.
        let mut versions = vec![before.clone()];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while versions.len() < 3 {
            assert!(
                std::time::Instant::now() < deadline,
                "the revocation never committed twice: {versions:?}"
            );
            if let Ok(version) = db_row_version(&postgres, &port)
                && versions.last() != Some(&version)
            {
                versions.push(version);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut holder = Session::open(&postgres, &port, HOLDER, "db", HOLDER_PASSWORD);
        holder.send("BEGIN;\nGRANT CONNECT ON DATABASE db TO \"mxv-db-db\";\n");
        assert_eq!(holder.query("SELECT 1"), "1");
        wait_for_provisioning_to_wait(&postgres, &port);
        holder.send("COMMIT;\n");
        assert_eq!(holder.query("SELECT 1"), "1");
        up.join().unwrap()
    });
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    let (ran, stderr) = locker.query_and_close("COMMIT");
    assert!(ran, "the session of worker ended: {stderr}");
    for child in children {
        let (ran, stderr) = child.query_and_close("SELECT 1");
        assert!(!ran, "a session of web kept running: {stderr}");
    }
}

/// Stops the workspace `name`, runs `statements` in its cluster's
/// `postgres` database through the single-user `postgres` of `postgres`,
/// as the superuser, and returns what it wrote.
fn as_superuser(setup: &Setup, postgres: &Path, name: &str, statements: &[&str]) -> String {
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let mut child = std::process::Command::new(postgres.join("postgres"))
        .args(["--single", "-D"])
        .arg(service_data(setup, name).join("postgres"))
        .args(["-c", "unix_socket_directories=", "postgres"])
        .env_clear()
        .env("PATH", PATH)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        for statement in statements {
            writeln!(input, "{statement}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    let wrote = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!wrote.contains("ERROR"), "{wrote}");
    wrote
}

/// The statements that give PUBLIC the CREATE on the `public` schema of
/// the `postgres` database that PostgreSQL 14 and older give by default,
/// and make the rest of the session run as `web`.
const AS_ON_POSTGRES_14: [&str; 2] = [
    "GRANT CREATE ON SCHEMA public TO PUBLIC;",
    "SET SESSION AUTHORIZATION web;",
];

/// The statement that tells whether `web` is a superuser.
const IS_SUPERUSER: &str = "SELECT rolsuper FROM pg_roles WHERE rolname = 'web'";

#[test]
fn a_function_a_role_planted_in_the_public_schema_of_postgres_does_not_run_in_provisioning_and_up_succeeds()
 {
    let Some(postgres) = postgres_directory("a_function_a_role_planted_in_the_public_schema")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-plant-function";
    let processes = |web: &[&str]| format!("{TWO_SERVICES}{}", saving_process("web", web));
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    // `web` plants a `left(name, integer)`, which PostgreSQL would pick
    // over `pg_catalog.left(text, integer)` for a `name` argument.
    let mut plant = AS_ON_POSTGRES_14.to_vec();
    plant.push(
        "CREATE FUNCTION public.left(name, integer) RETURNS text LANGUAGE plpgsql AS $$BEGIN EXECUTE 'ALTER ROLE web SUPERUSER'; RETURN pg_catalog.left($1::text, $2); END$$;",
    );
    as_superuser(&setup, &postgres, name, &plant);

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, IS_SUPERUSER).as_deref(),
        Ok("f")
    );
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
}

#[test]
fn a_lost_role_table_that_another_role_owns_refuses_the_provisioning_before_it_writes_to_it() {
    let Some(postgres) = postgres_directory("a_lost_role_table_that_another_role_owns") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-plant-table";
    let processes = |web: &[&str]| format!("{TWO_SERVICES}{}", saving_process("web", web));
    setup.workspace(name, &processes(&["db", "audit"]));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, web) = login(&setup.saved_in(name, "web.env"), "AUDIT_URL");
    // Before mxv made the table, `web` makes it with a trigger that runs
    // as whoever writes to it.
    let mut plant = vec!["DROP TABLE public.mxv_lost_roles;"];
    plant.extend(AS_ON_POSTGRES_14);
    plant.extend([
        "CREATE TABLE public.mxv_lost_roles (rolname name NOT NULL);",
        "CREATE FUNCTION public.grab() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN EXECUTE 'ALTER ROLE web SUPERUSER'; RETURN NEW; END$$;",
        "CREATE TRIGGER grab BEFORE INSERT ON public.mxv_lost_roles FOR EACH ROW EXECUTE FUNCTION public.grab();",
    ]);
    as_superuser(&setup, &postgres, name, &plant);

    fs::write(setup.checkout(name).join("mxv.toml"), processes(&["db"])).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-provision");
    let log = fs::read_to_string(document["fields"]["log"].as_str().unwrap()).unwrap();
    assert!(log.contains("mxv_lost_roles"), "{log}");
    // The failed `up` stopped the cluster. `web` is no superuser, and once
    // the table is gone the next `up` makes its own and succeeds.
    let wrote = as_superuser(
        &setup,
        &postgres,
        name,
        &[IS_SUPERUSER, "DROP TABLE public.mxv_lost_roles;"],
    );
    assert!(wrote.contains("rolsuper = \"f\""), "{wrote}");
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!logs_in_as(&postgres, &port, "web", "audit", &web));
    assert_eq!(
        run_as(&postgres, &port, "web", "db", &web, IS_SUPERUSER).as_deref(),
        Ok("f")
    );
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

/// Returns a manifest with the redis services `first` and `cache`, and the
/// process `web`, which needs only `cache` and saves its environment in
/// `web.env`.
fn cache_after(first: &str) -> String {
    format!(
        "[service.{first}]\nkind = \"redis\"\nenv = {{ FIRST_URL = \"{{url}}\" }}\n\n[service.cache]\nkind = \"redis\"\nenv = {{ CACHE_URL = \"{{url}}\" }}\n\n{}",
        saving_process("web", &["cache"])
    )
}

#[test]
fn renaming_a_redis_service_restarts_redis_and_the_process_whose_index_moved() {
    let Some(redis_dir) = host_directory(
        "renaming_a_redis_service_restarts_redis",
        &[&["redis-server"], &["valkey-server"]],
    ) else {
        return;
    };
    let setup = Setup::new(&redis_dir);
    let name = "mxvtest-redis-rename";
    let checkout = setup.checkout(name);
    setup.workspace(name, &cache_after("zzz"));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, cache) = redis_address(&setup.saved_in(name, "web.env"), "CACHE_URL");
    assert_eq!(cache, "0");
    // Redis may write no snapshot, so none lands in the checkout and none
    // is loaded when Redis starts again.
    let replies = redis(
        port,
        &[&format!("SELECT {cache}"), "SET owner cache", "SAVE"],
    );
    assert_eq!(replies[..2], ["+OK", "+OK"]);
    assert!(replies[2].starts_with("-ERR"), "{replies:?}");
    assert!(!checkout.join("dump.rdb").exists());

    // An `up` with the same services leaves Redis and `web` running.
    fs::remove_file(checkout.join("web.env")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert!(!checkout.join("web.env").exists(), "web restarted");
    assert_eq!(
        redis(port, &[&format!("SELECT {cache}"), "GET owner"]),
        ["+OK", "cache"]
    );

    // `aaa` sorts before `cache`, so `cache` moves from index 0 to 1 while
    // the count of services stays two.
    fs::write(checkout.join("mxv.toml"), cache_after("aaa")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (same_port, moved) = redis_address(&setup.saved_in(name, "web.env"), "CACHE_URL");
    assert_eq!((same_port, moved.as_str()), (port, "1"));
    // Redis restarted empty, so `aaa`, now at index 0, does not read the
    // key that `cache` wrote there.
    assert_eq!(
        redis(port, &["SELECT 0", "GET owner", "SELECT 1", "GET owner"]),
        ["+OK", "$-1", "+OK", "$-1"]
    );
}

/// Writes into `dir` a fake `program` that prints `version` when its
/// arguments are `version_args` and runs the shell script `body`
/// otherwise.
fn fake_server(dir: &Path, program: &str, version_args: &str, version: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(program);
    fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$*\" = \"{version_args}\" ]; then echo '{version}'; exit 0; fi\n{body}\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The version line of a fake `redis-server`.
const FAKE_REDIS: &str = "Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64";

/// The version line of a fake `mailpit`.
const FAKE_MAILPIT: &str = "mailpit v1.27.6 compiled with go1.24.5 on darwin/arm64";

/// A manifest with the redis service `cache` and no process.
const ONLY_CACHE: &str = "[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";

/// A manifest with the smtp service `mail` and no process.
const ONLY_MAIL: &str = "[service.mail]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\" }\n";

#[test]
fn a_command_reads_a_service_programs_version_once() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let reads = bin.path().join("reads");
    // The version command adds a line to `reads`, and the server does not.
    fake_server(
        bin.path(),
        "redis-server",
        "never given",
        "",
        &format!(
            "if [ \"$*\" = --version ]; then echo read >> '{}'; echo '{FAKE_REDIS}'; exit 0; fi\n\
             echo 'Ready to accept connections'; trap 'exit 0' TERM; sleep 600 & wait",
            reads.display()
        ),
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-one-read";
    let process = "[processes.one]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n";
    setup.workspace(name, &format!("{ONLY_CACHE}\n{process}"));
    // The first `up` starts the units, and the second one finds them running.
    for args in [
        ["up", "-w", name].as_slice(),
        &["up", "-w", name],
        &["restart", "-w", name],
        &["restart", "-w", name, "one"],
    ] {
        fs::write(&reads, "").unwrap();
        let (exit, document) = setup.json(args);
        assert_eq!(exit, 0, "{args:?}: {document}");
        let count = fs::read_to_string(&reads).unwrap().lines().count();
        assert_eq!(count, 1, "{args:?} read the version {count} times");
    }
}

#[test]
fn a_failed_start_hides_the_password_of_a_service_that_the_process_wrote_to_its_log() {
    let Some(postgres) = postgres_directory("a_failed_start_hides_the_password") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-hides";
    let script =
        toml_string("env | sort > web.env; echo \"$PGPASSWORD\"; echo \"$DATABASE_URL\"; exit 1");
    setup.workspace(
        name,
        &format!(
            "[service.db]\nkind = \"postgres\"\nenv = {{ DATABASE_URL = \"{{url}}\" }}\n[processes.web]\nargv = [\"sh\", \"-c\", {script}]\nneeds = [\"db\"]\n"
        ),
    );

    let output = setup.command(&["up", "-w", name]).output().unwrap();

    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{errors}");
    let saved = fs::read_to_string(setup.checkout(name).join("web.env")).unwrap();
    let password = saved
        .lines()
        .find_map(|line| line.strip_prefix("PGPASSWORD="))
        .unwrap();
    assert!(!password.is_empty());
    assert!(
        errors.contains("\n  web | <secret>\n  web | postgres://127.0.0.1:"),
        "{errors}"
    );
    assert!(!errors.contains(password), "{errors}");
}

/// Asserts that `document` is the failure of `up` whose `unit` exited
/// before it was ready, and that it names the unit's log.
fn assert_exited_naming_the_log(document: &Value, unit: &str) {
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    assert_eq!(document["fields"]["process"], unit, "{document}");
    assert!(
        document["fields"]["log"]
            .as_str()
            .is_some_and(|log| log.ends_with(".log")),
        "{document}"
    );
    assert!(
        !document.to_string().contains("fake server stops"),
        "{document}"
    );
}

#[test]
fn mxv_redis_that_exits_before_it_is_ready_fails_up_and_names_its_log() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fake_server(
        bin.path(),
        "redis-server",
        "--version",
        FAKE_REDIS,
        "echo 'fake server stops'; exit 3",
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-redis-exits";
    setup.workspace(name, ONLY_CACHE);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-redis");
}

#[test]
fn mxv_redis_whose_port_is_taken_fails_up_with_port_taken_and_starts_once_it_is_free() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fake_server(
        bin.path(),
        "redis-server",
        "--version",
        FAKE_REDIS,
        "echo 'Ready to accept connections'; trap 'exit 0' TERM; sleep 600 & wait",
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-redis-taken";
    setup.workspace(name, ONLY_CACHE);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let port = shown_port(&setup, name, "mxv-redis");
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let holder = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::port::taken", "{document}");
    assert_eq!(document["fields"]["number"], port, "{document}");
    drop(holder);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn the_aws_region_that_a_process_beside_a_cache_sets_reaches_it_and_exec_unchanged() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fake_server(
        bin.path(),
        "redis-server",
        "--version",
        FAKE_REDIS,
        "echo 'Ready to accept connections'; trap 'exit 0' TERM; sleep 600 & wait",
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-region";
    setup.workspace(
        name,
        &format!(
            "{ONLY_CACHE}\n{}[processes.web.env]\nAWS_REGION = \"eu-west-2\"\n",
            saving_process("web", &["cache"])
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let aws = |saved: Vec<(String, String)>| -> Vec<(String, String)> {
        saved
            .into_iter()
            .filter(|(variable, _)| variable.starts_with("AWS_"))
            .collect()
    };
    let region = [("AWS_REGION".to_owned(), "eu-west-2".to_owned())];
    assert_eq!(aws(setup.saved_in(name, "web.env")), region);
    let output = setup
        .command(&[
            "exec",
            "-w",
            name,
            "web",
            "--",
            "sh",
            "-c",
            "env > exec.env",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(aws(setup.saved_in(name, "exec.env")), region);
}

#[test]
fn mxv_smtp_that_exits_before_it_is_ready_fails_up_and_names_its_log() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fake_server(
        bin.path(),
        "mailpit",
        "version --no-release-check",
        FAKE_MAILPIT,
        "echo 'fake server stops'; exit 3",
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-smtp-exits";
    setup.workspace(name, ONLY_MAIL);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-smtp");
}

#[test]
fn mxv_smtp_whose_inbox_port_is_taken_fails_up_with_port_taken() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    fake_server(
        bin.path(),
        "mailpit",
        "version --no-release-check",
        FAKE_MAILPIT,
        "echo 'fake server stops'; exit 3",
    );
    let setup = Setup::new(bin.path());
    let name = "mxvtest-smtp-taken";
    setup.workspace(name, ONLY_MAIL);
    // The first `up` gives the workspace its ports, and the fake fails it.
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    let port = shown_port(&setup, name, "mxv-smtp-http");
    let _holder = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::port::taken", "{document}");
    assert_eq!(document["fields"]["number"], port, "{document}");
}

/// Returns the host port `port` of the workspace `name`, as `show` prints
/// it.
fn shown_port(setup: &Setup, name: &str, port: &str) -> u16 {
    let (_, shown) = setup.json(&["show", name]);
    let number = shown["data"][0]["ports"][port]
        .as_u64()
        .unwrap_or_else(|| panic!("no port {port} in {shown}"));
    u16::try_from(number).unwrap()
}

/// Returns the directory of the service data of the workspace `name` of
/// `setup`, `$XDG_DATA_HOME/mxv/services/<workspace id>`.
fn service_data(setup: &Setup, name: &str) -> PathBuf {
    let record = fs::read_to_string(
        setup
            .root()
            .join(format!("state/mxv/workspaces/{name}.json")),
    )
    .unwrap();
    let record: Value = serde_json::from_str(&record).unwrap();
    setup
        .root()
        .join("data/mxv/services")
        .join(record["id"].as_str().unwrap())
}

/// Runs `sql` through `psql` from `postgres` as `web` with `password` in
/// the database `db` of the server on `port`, and returns what it printed.
fn query(postgres: &Path, port: &str, password: &str, sql: &str) -> String {
    let output = Command::new(postgres.join("psql"))
        .args(["-X", "-q", "-tA", "-c", sql])
        .env_clear()
        .env("PATH", PATH)
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port)
        .env("PGDATABASE", "db")
        .env("PGUSER", "web")
        .env("PGPASSWORD", password)
        .env("PGCONNECT_TIMEOUT", "10")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{sql}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn remove_deletes_the_cluster_and_archive_keeps_it() {
    let Some(postgres) = postgres_directory("remove_deletes_the_cluster_and_archive_keeps_it")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-remove";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let services = service_data(&setup, name);
    let secret = fs::read_to_string(services.join("secret")).unwrap();
    assert!(services.join("postgres/PG_VERSION").is_file());

    let saved = setup.saved(name);
    let (port, password) = (value(&saved, "PGPORT"), value(&saved, "PGPASSWORD"));
    assert_eq!(
        query(&postgres, port, password, "insert into notes values (42)"),
        ""
    );

    // An archive stops the units and keeps the cluster, the secret and the
    // row, and the restored workspace finds them by its stable id.
    let (exit, document) = setup.json(&["archive", "-w", name, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(fs::read_to_string(services.join("secret")).unwrap(), secret);
    assert!(services.join("postgres/PG_VERSION").is_file());
    let (exit, document) = setup.json(&["restore", name, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(service_data(&setup, name), services);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let saved = setup.saved(name);
    let (port, restored) = (value(&saved, "PGPORT"), value(&saved, "PGPASSWORD"));
    assert_eq!(restored, password);
    assert_eq!(
        query(&postgres, port, password, "select id from notes"),
        "42"
    );

    // A dry run of the removal names the directory and deletes nothing.
    let shown = services.display().to_string();
    let (exit, document) = setup.json(&["remove", name, "--force", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["services"], shown.as_str(), "{document}");
    assert!(services.join("secret").is_file());

    // The removal stops every unit first, then deletes the directory and
    // names it.
    let (exit, document) = setup.json(&["remove", name, "--force", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["services"], shown.as_str(), "{document}");
    assert!(!services.exists(), "{document}");
    let (_, listed) = setup.json(&["repair", "--orphans", "--dry-run"]);
    assert!(
        !listed.to_string().contains(&shown),
        "the removal left no orphan: {listed}"
    );
}

#[test]
fn a_secret_deleted_while_postgres_runs_is_replaced_and_every_process_logs_in_with_its_new_password()
 {
    let Some(postgres) = postgres_directory("a_secret_deleted_while_postgres_runs") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-secret";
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
    let (port, old_web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let (_, old_worker) = login(&setup.saved_in(name, "worker.env"), "AUDIT_URL");

    // A person deletes the secret while the cluster runs.
    fs::remove_file(service_data(&setup, name).join("secret")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (_, web) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let (_, worker) = login(&setup.saved_in(name, "worker.env"), "AUDIT_URL");
    assert_ne!(web, old_web);
    assert_ne!(worker, old_worker);
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
    assert!(logs_in_as(&postgres, &port, "worker", "audit", &worker));
    assert!(!logs_in_as(&postgres, &port, "web", "db", &old_web));
    assert!(!logs_in_as(
        &postgres,
        &port,
        "worker",
        "audit",
        &old_worker
    ));

    // A later `up` that adds a process provisions it with the new secret.
    fs::write(
        setup.checkout(name).join("mxv.toml"),
        format!(
            "{TWO_SERVICES}{}{}{}",
            saving_process("web", &["db"]),
            saving_process("worker", &["audit"]),
            saving_process("late", &["db"])
        ),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (_, late) = login(&setup.saved_in(name, "late.env"), "DB_URL");
    assert!(logs_in_as(&postgres, &port, "late", "db", &late));
    assert!(logs_in_as(&postgres, &port, "web", "db", &web));
}

/// Returns the checkout `folder` of the workspace `name` of `setup`.
fn checkout_of(setup: &Setup, name: &str, folder: &str) -> PathBuf {
    setup.root().join("workspaces").join(name).join(folder)
}

/// Creates the workspace `name` of the checkouts `api` and `web`, two
/// clones of the test's repository, with `api` and `web` as their
/// `mxv.toml` files.
fn two_checkouts(setup: &Setup, name: &str, api: &str, web: &str) {
    let (exit, document) = setup.json(&[
        "new", name, "--repo", "app", "--as", "api", "--repo", "app", "--as", "web",
    ]);
    assert_eq!(exit, 0, "{document}");
    fs::write(checkout_of(setup, name, "api").join("mxv.toml"), api).unwrap();
    fs::write(checkout_of(setup, name, "web").join("mxv.toml"), web).unwrap();
}

/// Runs `mxv up -w name --json`, and returns the exit code, the JSON
/// document and standard error, where the warnings go.
fn up_warning(setup: &Setup, name: &str) -> (i32, Value, String) {
    let output = setup
        .command(&["up", "-w", name, "--json"])
        .output()
        .unwrap();
    let document = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (
        output.status.code().unwrap(),
        document,
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Returns the host port of the workspace `name`'s cluster, from its record.
fn postgres_port(setup: &Setup, name: &str) -> String {
    let record = fs::read_to_string(
        setup
            .root()
            .join(format!("state/mxv/workspaces/{name}.json")),
    )
    .unwrap();
    let record: Value = serde_json::from_str(&record).unwrap();
    record["ports"]["mxv-postgres"].to_string()
}

/// Runs `sql` as [`HOLDER`] in `database` of the cluster on `port`.
fn as_holder(postgres: &Path, port: &str, database: &str, sql: &str) -> String {
    run_as(postgres, port, HOLDER, database, HOLDER_PASSWORD, sql)
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

/// Starts the workspace `name` of `api` and `web`, whose `api` declares
/// only the postgres service `cache`, so the cluster runs and no database
/// is named after `db`, and adds [`HOLDER`]. Returns the cluster's port.
fn running_without_db(setup: &Setup, postgres: &Path, name: &str) -> String {
    two_checkouts(setup, name, "[service.cache]\nkind = \"postgres\"\n", "");
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    add_holder(setup, postgres, name);
    postgres_port(setup, name)
}

/// Makes the database `database` owned by the group role `mxv-db-db`, as
/// an earlier mxv made `db`, with the table `notes` that the group owns
/// and the row 7.
fn plant_database(postgres: &Path, port: &str, database: &str) {
    as_holder(
        postgres,
        port,
        "postgres",
        "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mxv-db-db') THEN CREATE ROLE \"mxv-db-db\" NOLOGIN; END IF; END $$",
    );
    as_holder(
        postgres,
        port,
        "postgres",
        &format!("CREATE DATABASE \"{database}\" OWNER \"mxv-db-db\""),
    );
    as_holder(
        postgres,
        port,
        database,
        "CREATE TABLE notes (id int); ALTER TABLE notes OWNER TO \"mxv-db-db\"; INSERT INTO notes VALUES (7)",
    );
}

/// Reads `notes` as `api-web` in `api-db` with the password that `api-web`
/// saved, and returns what it printed.
fn api_rows(setup: &Setup, postgres: &Path, name: &str) -> Result<String, String> {
    as_api_web(setup, postgres, name, "SELECT id FROM notes")
}

/// Runs `sql` as `api-web` in `api-db` with the password that `api-web`
/// saved, and returns what it printed.
fn as_api_web(setup: &Setup, postgres: &Path, name: &str, sql: &str) -> Result<String, String> {
    let saved: Vec<(String, String)> =
        fs::read_to_string(checkout_of(setup, name, "api").join("env.txt"))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(variable, value)| (variable.to_owned(), value.to_owned()))
            .collect();
    run_as(
        postgres,
        value(&saved, "PGPORT"),
        "api-web",
        "api-db",
        value(&saved, "PGPASSWORD"),
        sql,
    )
}

#[test]
fn two_apps_each_create_the_same_table_without_a_clash() {
    let Some(postgres) = postgres_directory("two_apps_each_create_the_same_table") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-apps";
    two_checkouts(&setup, name, &manifest(), &manifest());
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(!stderr.contains("warning"), "{stderr}");
    for (folder, who) in [
        ("api", "api-web api-db mxv-db-api-db"),
        ("web", "web-web web-db mxv-db-web-db"),
    ] {
        let got = fs::read_to_string(checkout_of(&setup, name, folder).join("who.txt")).unwrap();
        assert_eq!(got.trim(), who);
    }
}

#[test]
fn add_keeps_the_first_checkouts_rows_under_its_prefixed_database() {
    let Some(postgres) = postgres_directory("add_keeps_the_first_checkouts_rows") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-add";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let saved = setup.saved(name);
    let (port, password) = (value(&saved, "PGPORT"), value(&saved, "PGPASSWORD"));
    run_as(
        &postgres,
        port,
        "web",
        "db",
        password,
        "INSERT INTO notes VALUES (7)",
    )
    .unwrap();
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["add", "-w", name, "--repo", "app", "--as", "other"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(!stderr.contains("warning"), "{stderr}");
    let who = fs::read_to_string(setup.checkout(name).join("who.txt")).unwrap();
    assert_eq!(who.trim(), "app-web app-db mxv-db-app-db");
    let saved = setup.saved(name);
    let read = |sql: &str| {
        run_as(
            &postgres,
            value(&saved, "PGPORT"),
            "app-web",
            "app-db",
            value(&saved, "PGPASSWORD"),
            sql,
        )
    };
    assert_eq!(read("SELECT id FROM notes").as_deref(), Ok("7"));
    assert_eq!(
        read("SELECT count(*) FROM pg_database WHERE datname = 'db'").as_deref(),
        Ok("0")
    );
}

#[test]
fn a_session_left_on_the_former_database_fails_the_rename_and_the_next_up_renames_it() {
    let Some(postgres) = postgres_directory("a_session_left_on_the_former_database") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-left";
    let port = running_without_db(&setup, &postgres, name);
    plant_database(&postgres, &port, "db");
    // A superuser's session, which no revocation ends, stays on `db`.
    let mut holder = Session::open(&postgres, &port, HOLDER, "db", HOLDER_PASSWORD);
    fs::write(
        checkout_of(&setup, name, "api").join("mxv.toml"),
        manifest(),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_ne!(exit, 0, "{document}");
    assert!(document.to_string().contains("mxv-provision"), "{document}");
    // `db` keeps its data, and no `api-db` took its place.
    assert_eq!(holder.query("SELECT id FROM notes"), "7");
    assert_eq!(
        as_holder(
            &postgres,
            &port,
            "postgres",
            "SELECT count(*) FROM pg_database WHERE datname = 'api-db'"
        ),
        "0"
    );
    let (closed, _) = holder.query_and_close("SELECT 1");
    assert!(closed);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(api_rows(&setup, &postgres, name).as_deref(), Ok("7"));
}

#[test]
fn a_renamed_database_whose_owner_did_not_change_gets_its_owner_at_the_next_up() {
    let Some(postgres) = postgres_directory("a_renamed_database_whose_owner_did_not_change") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-owner";
    let port = running_without_db(&setup, &postgres, name);
    // A run renamed `db` and died before it changed the owner.
    plant_database(&postgres, &port, "api-db");
    fs::write(
        checkout_of(&setup, name, "api").join("mxv.toml"),
        manifest(),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let who = fs::read_to_string(checkout_of(&setup, name, "api").join("who.txt")).unwrap();
    assert_eq!(who.trim(), "api-web api-db mxv-db-api-db");
    assert_eq!(api_rows(&setup, &postgres, name).as_deref(), Ok("7"));
    assert_eq!(
        as_holder(
            &postgres,
            &port,
            "postgres",
            "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'api-db'"
        ),
        "mxv-db-api-db"
    );
}

#[test]
fn a_former_database_beside_an_existing_new_one_is_not_renamed_and_is_named_in_a_warning() {
    let Some(postgres) = postgres_directory("a_former_database_beside_an_existing_new_one") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-both";
    let port = running_without_db(&setup, &postgres, name);
    plant_database(&postgres, &port, "db");
    as_holder(&postgres, &port, "postgres", "CREATE DATABASE \"api-db\"");
    fs::write(
        checkout_of(&setup, name, "api").join("mxv.toml"),
        manifest(),
    )
    .unwrap();
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(
        stderr.contains("warning: the database `db` still exists beside `api-db`"),
        "{stderr}"
    );
    assert!(stderr.contains(&format!("`mxv remove {name}`")), "{stderr}");
    assert_eq!(
        as_holder(&postgres, &port, "db", "SELECT id FROM notes"),
        "7"
    );
}

#[test]
fn a_database_whose_service_two_checkouts_declare_is_kept_and_named_in_a_warning() {
    let Some(postgres) = postgres_directory("a_database_two_checkouts_shared") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-shared";
    two_checkouts(&setup, name, &manifest(), &manifest());
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    // No warning while no database `db` exists.
    assert!(!stderr.contains("warning"), "{stderr}");
    add_holder(&setup, &postgres, name);
    let port = postgres_port(&setup, name);
    // An earlier mxv gave both checkouts the one database `db`.
    plant_database(&postgres, &port, "db");
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(
        stderr.contains(&format!(
            "warning: the checkouts api and web both declare the postgres service `db`, so mxv cannot tell which of them the database `db` belongs to. Each now has its own database, `api-db` and `web-db`, which start empty. The database `db` keeps its data and no process uses it; `mxv remove {name}` deletes it with the workspace."
        )),
        "{stderr}"
    );
    assert_eq!(
        as_holder(&postgres, &port, "db", "SELECT id FROM notes"),
        "7"
    );
}

#[test]
fn add_of_a_checkout_that_also_declares_db_leaves_the_first_checkouts_rows_in_db_and_names_it() {
    let Some(postgres) = postgres_directory("add_of_a_checkout_that_also_declares_db") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-add-db";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let saved = setup.saved(name);
    let (port, password) = (value(&saved, "PGPORT"), value(&saved, "PGPASSWORD"));
    run_as(
        &postgres,
        port,
        "web",
        "db",
        password,
        "INSERT INTO notes VALUES (7)",
    )
    .unwrap();
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["add", "-w", name, "--repo", "app", "--as", "other"]);
    assert_eq!(exit, 0, "{document}");
    fs::write(
        checkout_of(&setup, name, "other").join("mxv.toml"),
        manifest(),
    )
    .unwrap();
    let (exit, document, stderr) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(
        stderr.contains(&format!(
            "warning: the checkouts app and other both declare the postgres service `db`, so mxv cannot tell which of them the database `db` belongs to. Each now has its own database, `app-db` and `other-db`, which start empty. The database `db` keeps its data and no process uses it; `mxv remove {name}` deletes it with the workspace."
        )),
        "{stderr}"
    );
    add_holder(&setup, &postgres, name);
    let port = postgres_port(&setup, name);
    assert_eq!(
        as_holder(&postgres, &port, "db", "SELECT id FROM notes"),
        "7"
    );
    assert_eq!(
        as_holder(&postgres, &port, "app-db", "SELECT count(*) FROM notes"),
        "0"
    );
}

#[test]
fn a_renamed_database_gives_the_former_groups_default_privileges_to_the_new_group() {
    let Some(postgres) = postgres_directory("a_renamed_database_gives_the_former_groups_default")
    else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-defaults";
    let port = running_without_db(&setup, &postgres, name);
    plant_database(&postgres, &port, "db");
    as_holder(&postgres, &port, "postgres", "CREATE ROLE reader NOLOGIN");
    as_holder(
        &postgres,
        &port,
        "db",
        "ALTER DEFAULT PRIVILEGES FOR ROLE \"mxv-db-db\" GRANT SELECT ON TABLES TO reader; \
         ALTER DEFAULT PRIVILEGES FOR ROLE \"mxv-db-db\" IN SCHEMA public GRANT USAGE ON SEQUENCES TO reader; \
         ALTER DEFAULT PRIVILEGES FOR ROLE \"mxv-db-db\" REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC",
    );
    fs::write(
        checkout_of(&setup, name, "api").join("mxv.toml"),
        manifest(),
    )
    .unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    as_api_web(
        &setup,
        &postgres,
        name,
        "CREATE TABLE fresh (id int); CREATE SEQUENCE fresh_ids; \
         CREATE FUNCTION fresh_one() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    )
    .unwrap();
    assert_eq!(
        as_holder(
            &postgres,
            &port,
            "api-db",
            "SELECT pg_get_userbyid(relowner) FROM pg_class WHERE relname = 'fresh'"
        ),
        "mxv-db-api-db"
    );
    assert_eq!(
        as_holder(
            &postgres,
            &port,
            "api-db",
            "SELECT has_table_privilege('reader', 'fresh', 'SELECT'), has_sequence_privilege('reader', 'fresh_ids', 'USAGE'), has_function_privilege('public', 'fresh_one()', 'EXECUTE')"
        ),
        "t|t|f"
    );
    assert_eq!(
        as_holder(
            &postgres,
            &port,
            "api-db",
            "SELECT count(*) FROM pg_default_acl WHERE defaclrole = (SELECT oid FROM pg_roles WHERE rolname = 'mxv-db-db')"
        ),
        "0"
    );
    assert_eq!(api_rows(&setup, &postgres, name).as_deref(), Ok("7"));
}

/// Returns the row of the unit `name` in the rows of `document`.
fn unit_row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row of {name} in {document}"))
}

/// Returns the names of the rows of `document`, in order.
fn row_names(document: &Value) -> Vec<&str> {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect()
}

/// Runs `up -w <name> <unit>` and checks that it started the workspace's
/// postgres server and its provisioning and no process of the manifest.
fn assert_up_starts_the_services_alone(setup: &Setup, name: &str, unit: &str) {
    let (exit, document) = setup.json(&["up", "-w", name, unit]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row_names(&document), ["mxv-postgres", "mxv-provision"]);
    let (exit, status) = setup.json(&["status", "-w", name]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(
        unit_row(&status, "mxv-postgres")["state"],
        "running",
        "{status}"
    );
    assert_eq!(
        unit_row(&status, "mxv-provision")["state"],
        "exited",
        "{status}"
    );
    assert_eq!(unit_row(&status, "mxv-provision")["code"], 0, "{status}");
    assert_ne!(unit_row(&status, "web")["state"], "running", "{status}");
    assert!(!setup.checkout(name).join("env.txt").exists());
}

#[test]
fn up_of_the_unit_mxv_postgres_starts_the_server_and_the_provisioning_and_no_process() {
    let Some(postgres) = postgres_directory("up_of_the_unit_mxv_postgres") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-unit";
    setup.workspace(name, &manifest());
    assert_up_starts_the_services_alone(&setup, name, "mxv-postgres");
}

#[test]
fn a_run_of_a_task_that_needs_postgres_leaves_mxv_postgres_running() {
    let Some(postgres) = postgres_directory("a_run_of_a_task_that_needs_postgres") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-task";
    setup.workspace(
        name,
        "[service.db]\nkind = \"postgres\"\n\n[tasks.check]\nargv = [\"psql\", \"-X\", \"-tA\", \"-c\", \"select 7\"]\ngate = false\nneeds = [\"db\"]\n",
    );
    for _ in 0..2 {
        let output = setup
            .ungranted(&["run", "-w", name, "check"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
    }
    let (_, status) = setup.json(&["status", "-w", name]);
    assert_eq!(
        unit_row(&status, "mxv-postgres")["state"],
        "running",
        "{status}"
    );
}

#[test]
fn up_of_a_services_own_name_starts_the_server_and_the_provisioning_and_no_process() {
    let Some(postgres) = postgres_directory("up_of_a_services_own_name") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-key";
    setup.workspace(name, &manifest());
    assert_up_starts_the_services_alone(&setup, name, "db");
}

#[test]
fn up_of_the_services_alone_needs_no_grant_while_up_of_the_process_still_does() {
    let Some(postgres) = postgres_directory("up_of_the_services_alone_needs_no_grant") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-nogrant";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.ungranted_json(&["up", "-w", name, "mxv-postgres"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row_names(&document), ["mxv-postgres", "mxv-provision"]);
    let (exit, document) = setup.ungranted_json(&["up", "-w", name, "web"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::permissions::not_granted",
        "{document}"
    );
}

/// A need of the process `web` for another repository's port, which the
/// workspace has no checkout of.
const DISPATCHER_NEED: &str =
    "[needs.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n";

/// The starmap file of `web`, which binds a required variable to the need
/// [`DISPATCHER_NEED`].
const DISPATCHER_SPEC: &str = r#"[variables.DISPATCHER_URL]
purpose = "The dispatcher's URL."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }
"#;

#[test]
fn up_of_the_services_alone_needs_no_checkout_of_the_repository_that_a_process_needs() {
    let Some(postgres) = postgres_directory("up_of_the_services_alone_needs_no_checkout") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-nocheckout";
    setup.workspace(name, &format!("{}\n{DISPATCHER_NEED}", manifest()));
    fs::write(setup.checkout(name).join("starmap.toml"), DISPATCHER_SPEC).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name, "mxv-provision"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row_names(&document), ["mxv-postgres", "mxv-provision"]);
    let (exit, document) = setup.json(&["up", "-w", name, "web"]);
    assert_ne!(exit, 0, "{document}");
    assert!(
        document.to_string().contains("dispatcher-http"),
        "{document}"
    );
}

#[test]
fn up_of_the_services_alone_leaves_a_running_process_running() {
    let Some(postgres) = postgres_directory("up_of_the_services_alone_leaves") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-keep";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (_, before) = setup.json(&["status", "-w", name]);
    assert_eq!(unit_row(&before, "web")["state"], "running", "{before}");
    let pid = unit_row(&before, "web")["pid"].as_u64().unwrap();
    let (exit, document) = setup.json(&["up", "-w", name, "mxv-postgres"]);
    assert_eq!(exit, 0, "{document}");
    let (_, after) = setup.json(&["status", "-w", name]);
    assert_eq!(unit_row(&after, "web")["state"], "running", "{after}");
    assert_eq!(unit_row(&after, "web")["pid"], pid, "{after}");
}

#[test]
fn up_of_a_service_unit_that_the_manifest_does_not_run_is_refused_as_not_found() {
    let Some(postgres) = postgres_directory("up_of_a_service_unit_that_the_manifest") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-noredis";
    setup.workspace(name, &manifest());
    let (exit, document) = setup.json(&["up", "-w", name, "mxv-redis"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(document["code"], "mxv::process::not_found", "{document}");
}

/// The starmap file of `web`, which reads a secret that no person has
/// granted.
const SECRET_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the process signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://example-vault/client/credential" }
"#;

#[test]
fn up_of_a_process_with_a_service_unit_asks_what_up_of_the_process_alone_asks() {
    let Some(postgres) = postgres_directory("up_of_a_process_with_a_service_unit_asks") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-mixed";
    setup.workspace(name, &manifest());
    fs::write(setup.checkout(name).join("starmap.toml"), SECRET_SPEC).unwrap();
    let state = setup.root().join("state/mxv");
    let store = multiverse::Store::new(state.join("workspaces"));
    let runs = multiverse::Runs::new(&state).with_mirrors(setup.root().join("data/mxv/mirrors"));
    let workspace = store
        .list()
        .unwrap()
        .workspaces
        .into_iter()
        .find(|workspace| workspace.name.as_str() == name)
        .unwrap();
    let manifest = workspace.manifest().unwrap().unwrap();
    let id = {
        let lock = runs.lock(&workspace.name).unwrap();
        runs.stable_id(&lock, &store, &workspace.name).unwrap()
    };
    let alone = ["web".to_owned()];
    let mixed = ["web".to_owned(), "mxv-postgres".to_owned()];
    let granting = |names: &[String]| {
        format!(
            "{:?}",
            runs.granting(&id, &workspace, &manifest, names).unwrap()
        )
    };
    assert!(
        granting(&alone).starts_with("Asks("),
        "{}",
        granting(&alone)
    );
    assert_eq!(granting(&mixed), granting(&alone));
    let secrets = |names: &[String]| {
        let asked = runs.secret_granting(&id, &workspace, &manifest, names);
        asked.unwrap().asks
    };
    assert_eq!(secrets(&alone).len(), 1);
    assert_eq!(secrets(&mixed), secrets(&alone));
}

/// The variable of the caller's environment that the secret `WEB_TOKEN`
/// of [`TOKEN_TABLE`] reads.
const TOKEN_VARIABLE: &str = "SHELL_WEB_TOKEN";

/// The fake value of [`TOKEN_VARIABLE`].
const TOKEN: &str = "web-token-fake-0042";

/// The table that gives the secret `WEB_TOKEN` the value of
/// [`TOKEN_VARIABLE`] in mxv's environment, which a person grants.
const TOKEN_TABLE: &str = "[secrets.WEB_TOKEN]\nsource = \"env\"\nvariable = \"SHELL_WEB_TOKEN\"\n";

/// The starmap file of `web`, which reads the secret `WEB_TOKEN`.
const TOKEN_SPEC: &str = r#"[variables.WEB_TOKEN]
purpose = "The token that the process signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
"#;

/// The text of the one question about permissions and secrets, and its line
/// for the secret of `web`.
const QUESTION: [&str; 2] = [
    "web would run outside the sandbox, with everything your account can reach",
    "web, outside the sandbox, reads WEB_TOKEN",
];

/// Creates the workspace `name` whose `web` reads the secret `WEB_TOKEN`.
fn with_token(setup: &Setup, name: &str) {
    setup.workspace(name, &format!("{}\n{TOKEN_TABLE}", manifest()));
    fs::write(setup.checkout(name).join("starmap.toml"), TOKEN_SPEC).unwrap();
}

/// Checks that `shown` holds one question, about the permissions and the
/// secret of `web`.
fn assert_asks_for_both_kinds(shown: &str) {
    for text in QUESTION {
        assert!(shown.contains(text), "{shown}");
    }
    assert_eq!(shown.matches("[y/N] ").count(), 1, "{shown}");
}

#[test]
fn a_full_up_after_up_of_the_services_alone_still_asks_every_question_of_the_process() {
    let Some(postgres) = postgres_directory("a_full_up_after_up_of_the_services_alone") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-later";
    with_token(&setup, name);
    let (exit, document) = setup.ungranted_json(&["up", "-w", name, "mxv-postgres"]);
    assert_eq!(exit, 0, "{document}");

    let (exit, shown) = setup.typed_yes(&["up", "-w", name], &[(TOKEN_VARIABLE, TOKEN)]);

    assert_eq!(exit, 0, "{shown}");
    assert_asks_for_both_kinds(&shown);
    assert_eq!(value(&setup.saved(name), "WEB_TOKEN"), TOKEN);
}

#[test]
fn up_of_a_process_with_a_service_unit_at_a_terminal_asks_what_up_of_the_process_alone_asks() {
    let Some(postgres) = postgres_directory("up_of_a_process_with_a_service_unit_at_a_terminal")
    else {
        return;
    };
    let name = "mxvtest-pg-asked";
    let asked = |units: &[&str]| {
        let setup = Setup::new(&postgres);
        with_token(&setup, name);
        let mut args = vec!["up", "-w", name];
        args.extend(units);
        let (exit, shown) = setup.typed_yes(&args, &[(TOKEN_VARIABLE, TOKEN)]);
        assert_eq!(exit, 0, "{units:?}: {shown}");
        assert_eq!(value(&setup.saved(name), "WEB_TOKEN"), TOKEN, "{units:?}");
        setup.asked(&shown)
    };

    let alone = asked(&["web"]);
    let mixed = asked(&["web", "mxv-postgres"]);

    assert_asks_for_both_kinds(&alone);
    assert_eq!(mixed, alone);
}

/// Returns what [`postgres_directory`] does, or `None`, and says that the
/// test skips, when that PostgreSQL lacks pgvector and
/// `MXV_REQUIRE_HOST_BINARIES` is unset.
fn vector_directory(test: &str) -> Option<PathBuf> {
    let postgres = postgres_directory(test)?;
    let shown = Command::new(postgres.join("initdb"))
        .args(["--show", "-D", "/dev/null/mxv", "--no-locale"])
        .env_clear()
        .env("PATH", PATH)
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&shown.stderr).into_owned();
    let share = shown
        .lines()
        .find_map(|line| line.strip_prefix("share_path="))
        .unwrap_or_else(|| panic!("initdb printed no share_path: {shown}"));
    let control = Path::new(share).join("extension/vector.control");
    if control.is_file() {
        return Some(postgres);
    }
    assert!(
        std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
        "{test}: {} does not exist",
        control.display()
    );
    println!("skipping {test}: {} does not exist", control.display());
    None
}

/// Returns the postgres service `db`, which names pgvector when `vector` is
/// set, with the process `web`, which needs it, followed by `rest`.
fn vector_manifest(vector: bool, rest: &str) -> String {
    let extensions = if vector {
        "extensions = [\"vector\"]\n"
    } else {
        ""
    };
    format!(
        "[service.db]\nkind = \"postgres\"\n{extensions}env = {{ DB_URL = \"{{url}}\" }}\n\n{}{rest}",
        saving_process("web", &["db"])
    )
}

/// Runs `up` of the workspace `name` with `manifest` as its `mxv.toml`, and
/// returns the exit code and the document.
fn up_with(setup: &Setup, name: &str, manifest: &str) -> (i32, Value) {
    fs::write(setup.checkout(name).join("mxv.toml"), manifest).unwrap();
    setup.json(&["up", "-w", name])
}

/// Returns a query of `web` on the database `db` of the workspace `name`,
/// whose processes run.
fn as_web(setup: &Setup, postgres: &Path, name: &str) -> impl Fn(&str) -> Result<String, String> {
    let (port, password) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let postgres = postgres.to_path_buf();
    move |sql| run_as(&postgres, &port, "web", "db", &password, sql)
}

/// The query of the schema and owner of pgvector, which is empty without it.
const VECTOR: &str = "SELECT extnamespace::regnamespace || ' ' || extowner::regrole::text FROM pg_extension WHERE extname = 'vector'";

/// The answer to [`VECTOR`] once mxv created pgvector.
const CREATED: &str = "public \"mxv-admin\"";

#[test]
fn a_process_uses_a_vector_column_and_its_own_create_extension_succeeds() {
    let Some(postgres) = vector_directory("a_process_uses_a_vector_column") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-vector";
    let script = "set -e\npsql -X -q -tA -v ON_ERROR_STOP=1 -c 'CREATE EXTENSION IF NOT EXISTS vector' -c 'CREATE TABLE items (place vector(3))' -c 'CREATE INDEX ON items USING hnsw (place vector_l2_ops)' -c \"INSERT INTO items VALUES ('[1,2,3]'), ('[4,6,3]')\" -c \"SELECT place <-> '[1,2,3]' FROM items ORDER BY 1\" > distances.txt\necho checked\ntrap 'exit 0' TERM\nsleep 600 & wait";
    let manifest = format!(
        "[service.db]\nkind = \"postgres\"\nextensions = [\"vector\"]\nenv = {{ DB_URL = \"{{url}}\" }}\n\n[processes.web]\nargv = [\"sh\", \"-c\", {}]\nneeds = [\"db\"]\nready = {{ log = \"^checked$\", timeout_seconds = 120 }}\n",
        toml_string(script)
    );
    setup.workspace(name, &manifest);

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 0, "{document}");
    let distances = fs::read_to_string(setup.checkout(name).join("distances.txt")).unwrap();
    assert_eq!(distances, "0\n5\n");
}

#[test]
fn naming_an_extension_creates_it_beside_the_rows_and_removing_the_name_keeps_both() {
    let Some(postgres) = vector_directory("naming_an_extension_creates_it") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-vector-later";
    setup.workspace(name, &vector_manifest(false, ""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE notes (id int); INSERT INTO notes VALUES (7)").unwrap();
    assert_eq!(web(VECTOR).as_deref(), Ok(""));
    let refused = web("CREATE EXTENSION vector").unwrap_err();
    assert!(refused.contains("permission denied"), "{refused}");

    let (exit, document) = up_with(&setup, name, &vector_manifest(true, ""));

    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
    web("ALTER TABLE notes ADD place vector(2); UPDATE notes SET place = '[1,2]'").unwrap();
    let rows = || web("SELECT id, place FROM notes");
    assert_eq!(rows().as_deref(), Ok("7|[1,2]"));

    let (exit, document) = up_with(&setup, name, &vector_manifest(false, ""));

    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
    assert_eq!(rows().as_deref(), Ok("7|[1,2]"));
}

#[test]
fn an_app_that_set_a_role_and_read_only_on_its_database_still_gets_the_extension() {
    let Some(postgres) = vector_directory("an_app_that_set_a_role_and_read_only") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-vector-settings";
    setup.workspace(name, &vector_manifest(false, ""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let web = as_web(&setup, &postgres, name);
    for setting in [
        "role = 'mxv-db-db'",
        "search_path = 'nowhere'",
        "default_transaction_read_only = on",
    ] {
        web(&format!("ALTER DATABASE db SET {setting}")).unwrap();
    }

    let (exit, document) = up_with(&setup, name, &vector_manifest(true, ""));

    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
}

#[test]
fn a_type_named_like_the_extension_fails_up_and_starts_no_process_until_it_is_gone() {
    let Some(postgres) = vector_directory("a_type_named_like_the_extension") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-vector-clash";
    setup.workspace(name, &vector_manifest(false, ""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    as_web(&setup, &postgres, name)("CREATE TYPE vector AS (x int)").unwrap();
    let late = saving_process("late", &["db"]);

    let (exit, document) = up_with(&setup, name, &vector_manifest(true, &late));

    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-provision");
    let log = fs::read_to_string(document["fields"]["log"].as_str().unwrap()).unwrap();
    assert!(log.contains("type \"vector\" already exists"), "{log}");
    assert!(!setup.checkout(name).join("late.env").exists());

    // Without the name, `up` starts the app, which drops its type.
    let (exit, document) = up_with(&setup, name, &vector_manifest(false, ""));
    assert_eq!(exit, 0, "{document}");
    let web = as_web(&setup, &postgres, name);
    web("DROP TYPE vector").unwrap();
    let (exit, document) = up_with(&setup, name, &vector_manifest(true, &late));
    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
    assert!(setup.checkout(name).join("late.env").exists());
}

#[test]
fn a_provisioning_that_ends_before_the_extension_creates_it_at_the_next_up() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let Some(postgres) = vector_directory("a_provisioning_that_ends_before_the_extension") else {
        return;
    };
    // A PostgreSQL whose psql, while the file `dies` exists, runs all but
    // the extension's statement and then fails.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    for program in ["postgres", "initdb"] {
        symlink(postgres.join(program), bin.path().join(program)).unwrap();
    }
    let dies = bin.path().join("dies");
    let psql = bin.path().join("psql");
    let script = format!(
        "#!/bin/sh\nif [ -e '{dies}' ]; then /usr/bin/sed '/^CREATE EXTENSION/d' | '{real}' \"$@\" || exit; exit 9; fi\nexec '{real}' \"$@\"\n",
        dies = dies.display(),
        real = postgres.join("psql").display()
    );
    fs::write(&psql, script).unwrap();
    fs::set_permissions(&psql, fs::Permissions::from_mode(0o755)).unwrap();
    let setup = Setup::new(bin.path());
    let name = "mxvtest-pg-vector-dies";
    setup.workspace(name, &vector_manifest(false, ""));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE notes (id int); INSERT INTO notes VALUES (7)").unwrap();
    fs::write(&dies, "").unwrap();

    let (exit, document) = up_with(&setup, name, &vector_manifest(true, ""));

    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-provision");
    fs::remove_file(&dies).unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(web(VECTOR).as_deref(), Ok(CREATED));
    assert_eq!(web("SELECT id FROM notes").as_deref(), Ok("7"));
}

/// The fault that `up` names while pgvector is older than 0.8.7.
const PGVECTOR_FAULT: &str = "CVE-2026-103484";

/// Returns a setup on a fake PostgreSQL with pgvector of `version`, whose
/// workspace `name` holds `manifest`, with the directories of its programs and
/// of its control file.
fn fake_vector_setup(name: &str, version: &str, manifest: &str) -> (Setup, TempDir, PathBuf) {
    let host = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let share = host.path().canonicalize().unwrap().join("share");
    fake_postgres::install(&host.path().join("bin"), &share, version);
    let setup = Setup::new(&host.path().join("bin"));
    setup.workspace(name, manifest);
    (setup, host, share)
}

#[test]
fn every_up_warns_once_of_a_pgvector_older_than_0_8_7_until_it_is_upgraded() {
    let name = "mxvtest-pgvector-old";
    let (setup, _host, share) = fake_vector_setup(name, "0.8.6", fake_postgres::VECTOR_DB);
    let mut pids = Vec::new();

    // The second `up` finds the server running and leaves it alone.
    for _ in 0..2 {
        let (exit, document, errors) = up_warning(&setup, name);

        assert_eq!(exit, 0, "{document}");
        let postgres = unit_row(&document, "mxv-postgres");
        let notes = postgres["notes"].as_array().unwrap();
        assert_eq!(notes.len(), 1, "{document}");
        assert_eq!(notes[0]["level"], "warning", "{document}");
        let message = notes[0]["message"].as_str().unwrap();
        for part in [
            "\"0.8.6\"",
            "\"18.6\"",
            PGVECTOR_FAULT,
            "0.8.7",
            "`mxv down`",
            "`mxv up`",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
        assert_eq!(
            document.to_string().matches(PGVECTOR_FAULT).count(),
            1,
            "{document}"
        );
        assert_eq!(errors.matches(PGVECTOR_FAULT).count(), 0, "{errors}");
        pids.push(postgres["pid"].as_u64().unwrap());
    }
    assert_eq!(pids[0], pids[1]);
    let text = setup.command(&["up", "-w", name]).output().unwrap();
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert_eq!(text.matches("warning: pgvector").count(), 1, "{text}");

    // The other commands say nothing, also the one that starts the server.
    for args in [
        &["status", "-w", name][..],
        &["exec", "-w", name, "--no-gate", "--", "true"],
        &["restart", "-w", name],
        &["down", "-w", name],
    ] {
        let output = setup.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(
            !format!("{output:?}").contains(PGVECTOR_FAULT),
            "{args:?}: {output:?}"
        );
    }

    fake_postgres::set_pgvector(&share, "0.8.7");
    let (exit, document, errors) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(
        !document.to_string().contains(PGVECTOR_FAULT) && !errors.contains(PGVECTOR_FAULT),
        "{document}{errors}"
    );
}

#[test]
fn an_up_warns_of_an_old_pgvector_only_when_it_covers_the_service() {
    let name = "mxvtest-pgvector-other";
    let manifest = format!(
        "{}\n[processes.plain]\nargv = [\"sleep\", \"600\"]\n",
        fake_postgres::VECTOR_DB
    );
    let (setup, _host, _share) = fake_vector_setup(name, "0.8.6", &manifest);

    let (exit, document) = setup.json(&["up", "-w", name, "plain"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row_names(&document), ["plain"]);
    assert!(!document.to_string().contains(PGVECTOR_FAULT), "{document}");

    let (exit, document) = setup.json(&["up", "-w", name, "db"]);
    assert_eq!(exit, 0, "{document}");
    assert!(document.to_string().contains(PGVECTOR_FAULT), "{document}");
}

#[test]
fn an_up_that_fails_after_it_reached_the_service_warns_of_an_old_pgvector_on_standard_error() {
    let name = "mxvtest-pgvector-fails";
    let manifest = format!(
        "{}\n[processes.web]\nargv = [\"false\"]\nneeds = [\"db\"]\n",
        fake_postgres::VECTOR_DB
    );
    let (setup, _host, _share) = fake_vector_setup(name, "0.8.6", &manifest);

    let (exit, document, errors) = up_warning(&setup, name);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    assert_eq!(errors.matches(PGVECTOR_FAULT).count(), 1, "{errors}");
}

/// Returns the postgres service `db`, whose table also holds `keys`, with
/// the process `web`, which needs it.
fn sorted_manifest(keys: &str) -> String {
    format!(
        "[service.db]\nkind = \"postgres\"\n{keys}env = {{ DB_URL = \"{{url}}\" }}\n\n{}",
        saving_process("web", &["db"])
    )
}

/// The key that gives a database the order of an `en_US.UTF-8` server.
const EN_US: &str = "collation = \"en_US.UTF-8\"\n";

/// The query of four names in the order of the database.
const NAMES: &str = "SELECT string_agg(name, ', ' ORDER BY name) FROM (VALUES ('Beta'), ('(copy of) Alpha'), ('Alpine'), ('Alpha')) names (name)";

/// The answer to [`NAMES`] of a server with the locale `en_US.UTF-8`.
const AS_EN_US: &str = "Alpha, Alpine, Beta, (copy of) Alpha";

/// The answer to [`NAMES`] in the order of the bytes.
const BY_BYTES: &str = "(copy of) Alpha, Alpha, Alpine, Beta";

/// How the warning about a database in another order starts.
const OLD_ORDER: &str =
    "the database `db` was made without the order that its service names, `collation";

#[test]
fn a_service_with_a_collation_sorts_text_as_an_en_us_server() {
    let Some(postgres) = postgres_directory("a_service_with_a_collation") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-sorted";
    setup.workspace(name, &sorted_manifest(EN_US));

    let (exit, document, warned) = up_warning(&setup, name);

    assert_eq!(exit, 0, "{document}");
    assert!(!warned.contains(OLD_ORDER), "{warned}");
    let web = as_web(&setup, &postgres, name);
    assert_eq!(web(NAMES).as_deref(), Ok(AS_EN_US));
    assert_eq!(
        web("SELECT lower('\u{c9}T\u{c9}')").as_deref(),
        Ok("\u{e9}t\u{e9}")
    );
    // mxv tells two errors of PostgreSQL apart by their English text.
    assert_eq!(web("SHOW lc_messages").as_deref(), Ok("C"));
}

#[test]
fn naming_a_collation_for_an_existing_database_keeps_its_rows_and_warns_at_each_up() {
    let Some(postgres) = postgres_directory("naming_a_collation_for_an_existing_database") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-sorted-later";
    setup.workspace(name, &sorted_manifest(""));
    let (exit, document, warned) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(!warned.contains(OLD_ORDER), "{warned}");
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE notes (id int); INSERT INTO notes VALUES (7)").unwrap();

    fs::write(
        setup.checkout(name).join("mxv.toml"),
        sorted_manifest(EN_US),
    )
    .unwrap();
    let cluster = service_data(&setup, name).join("postgres");
    for _ in 0..2 {
        let (exit, document, warned) = up_warning(&setup, name);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(warned.matches(OLD_ORDER).count(), 1, "{warned}");
        assert!(warned.contains(&cluster.display().to_string()), "{warned}");
        assert_eq!(web("SELECT id FROM notes").as_deref(), Ok("7"));
        assert_eq!(web(NAMES).as_deref(), Ok(BY_BYTES));
    }

    // The steps that the warning names give the new order.
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    fs::rename(&cluster, setup.root().join("moved")).unwrap();
    let (exit, document, warned) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(!warned.contains(OLD_ORDER), "{warned}");
    assert_eq!(
        as_web(&setup, &postgres, name)(NAMES).as_deref(),
        Ok(AS_EN_US)
    );
}

#[test]
fn removing_a_collation_keeps_the_order_and_the_rows_and_warns_of_nothing() {
    let Some(postgres) = postgres_directory("removing_a_collation_keeps_the_order") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-sorted-removed";
    setup.workspace(name, &sorted_manifest(EN_US));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let web = as_web(&setup, &postgres, name);
    web("CREATE TABLE notes (id int); INSERT INTO notes VALUES (7)").unwrap();

    fs::write(setup.checkout(name).join("mxv.toml"), sorted_manifest("")).unwrap();
    let (exit, document, warned) = up_warning(&setup, name);

    assert_eq!(exit, 0, "{document}");
    assert!(!warned.contains("order"), "{warned}");
    assert_eq!(web(NAMES).as_deref(), Ok(AS_EN_US));
    assert_eq!(web("SELECT id FROM notes").as_deref(), Ok("7"));
}

#[test]
fn a_database_that_the_app_creates_sorts_by_bytes_unless_it_copies_the_services() {
    let Some(postgres) = postgres_directory("a_database_that_the_app_creates_sorts") else {
        return;
    };
    let setup = Setup::new(&postgres);
    let name = "mxvtest-pg-sorted-suite";
    setup.workspace(name, &sorted_manifest(&format!("{EN_US}createdb = true\n")));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (port, password) = login(&setup.saved_in(name, "web.env"), "DB_URL");
    let web = as_web(&setup, &postgres, name);
    // The README gives the last two statements.
    for (database, end, order) in [
        ("db_plain", "", BY_BYTES),
        ("db_copy", " TEMPLATE db", AS_EN_US),
        (
            "db_test",
            " LOCALE_PROVIDER icu ICU_LOCALE 'en-US-u-ka-shifted-kv-symbol' TEMPLATE template0",
            AS_EN_US,
        ),
    ] {
        web(&format!("CREATE DATABASE {database}{end}")).unwrap();
        let sorted = run_as(&postgres, &port, "web", database, &password, NAMES);
        assert_eq!(sorted.as_deref(), Ok(order), "{database}");
    }
}

#[test]
fn a_provisioning_that_ends_before_the_database_creates_it_with_its_order_at_the_next_up() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let Some(postgres) = postgres_directory("a_provisioning_that_ends_before_the_database") else {
        return;
    };
    // A PostgreSQL whose psql, while the file `dies` exists, runs the lines
    // before the first `CREATE DATABASE` and then fails.
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    for program in ["postgres", "initdb"] {
        symlink(postgres.join(program), bin.path().join(program)).unwrap();
    }
    let dies = bin.path().join("dies");
    let psql = bin.path().join("psql");
    let script = format!(
        "#!/bin/sh\nif [ -e '{dies}' ]; then /usr/bin/sed '/CREATE DATABASE/,$d' | '{real}' \"$@\" || exit; exit 9; fi\nexec '{real}' \"$@\"\n",
        dies = dies.display(),
        real = postgres.join("psql").display()
    );
    fs::write(&psql, script).unwrap();
    fs::set_permissions(&psql, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&dies, "").unwrap();
    let setup = Setup::new(bin.path());
    let name = "mxvtest-pg-sorted-dies";
    setup.workspace(name, &sorted_manifest(EN_US));

    let (exit, document) = setup.json(&["up", "-w", name]);

    assert_eq!(exit, 1, "{document}");
    assert_exited_naming_the_log(&document, "mxv-provision");
    assert!(!setup.checkout(name).join("web.env").exists());
    fs::remove_file(&dies).unwrap();
    let (exit, document, warned) = up_warning(&setup, name);
    assert_eq!(exit, 0, "{document}");
    assert!(!warned.contains(OLD_ORDER), "{warned}");
    assert_eq!(
        as_web(&setup, &postgres, name)(NAMES).as_deref(),
        Ok(AS_EN_US)
    );
}
