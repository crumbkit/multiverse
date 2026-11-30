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
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find(|dir| {
        ["postgres", "initdb", "psql"]
            .iter()
            .all(|program| dir.join(program).is_file())
    });
    if found.is_none() {
        assert!(
            std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
            "{test}: no directory of PATH holds postgres, initdb and psql"
        );
        println!("skipping {test}: no directory of PATH holds postgres, initdb and psql");
    }
    found
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories and a PATH that holds PostgreSQL. It stops every workspace
/// it made when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The PATH of each run of mxv: the directory of PostgreSQL, then git's.
    path: String,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    fn new(postgres: &Path) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        repository(&dir.path().canonicalize().unwrap());
        let setup = Self {
            dir,
            path: format!("{}:{PATH}", postgres.display()),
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
        fs::read_to_string(self.checkout(name).join("env.txt"))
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

/// Returns the value of `variable` in `saved`.
fn value<'a>(saved: &'a [(String, String)], variable: &str) -> &'a str {
    saved
        .iter()
        .find(|(name, _)| name == variable)
        .map(|(_, value)| value.as_str())
        .unwrap_or_else(|| panic!("no {variable} in {saved:?}"))
}

/// Runs `psql` from `postgres` as `web` with `password` against the server
/// on `port`, and reports whether it logged in.
fn logs_in(postgres: &Path, port: &str, password: &str) -> bool {
    Command::new(postgres.join("psql"))
        .args(["-X", "-tA", "-c", "select 1"])
        .env_clear()
        .env("PATH", PATH)
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port)
        .env("PGDATABASE", "db")
        .env("PGUSER", "web")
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
