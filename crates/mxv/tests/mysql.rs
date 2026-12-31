//! End-to-end tests of the `mysql` service kind, which runs the host's
//! MySQL as the host app `mxv-mysql` of each workspace: `up` starts the
//! workspace's own server, creates each service's database and each need's
//! account, and gives the process its URL. The tests use the MySQL that
//! the test runner's PATH holds, and skip with a line that says so when it
//! holds none, unless `MXV_REQUIRE_HOST_BINARIES` is set, as CI sets it
//! after it installs MySQL.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that they and the code under test write, read the test runner's PATH and run mysql"
)]
#![expect(
    clippy::disallowed_types,
    reason = "the tests hold mysql client sessions open while mxv up ends them"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};
use crate::test_ports::PortBlock;

/// Returns the directory of the test runner's PATH that holds `mysqld`,
/// `mysql` and `mysql_config_editor`, or `None`, and says that the test
/// skips, when none does and `MXV_REQUIRE_HOST_BINARIES` is unset.
fn mysql_directory(test: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find(|dir| {
        ["mysqld", "mysql", "mysql_config_editor"]
            .iter()
            .all(|program| dir.join(program).is_file())
    });
    if found.is_none() {
        assert!(
            std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
            "{test}: no directory of PATH holds mysqld, mysql and mysql_config_editor"
        );
        println!(
            "skipping {test}: no directory of PATH holds mysqld, mysql and mysql_config_editor"
        );
    }
    found
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories and a PATH that holds the host's MySQL. Its data home lies
/// in a short directory of `/tmp`, because the server's socket path may
/// hold at most 103 bytes. It stops every workspace it made when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The data home, in `/tmp`.
    data: TempDir,
    /// The directory of the host's MySQL.
    mysql: PathBuf,
    /// The PATH of each run of mxv.
    path: String,
    /// Variables that each run of mxv also receives.
    extra: Vec<(String, String)>,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    fn new(mysql: &Path) -> Self {
        let dir = build_dir::test_dir();
        let root = dir.path().canonicalize().unwrap();
        repository(&root);
        git(&root, &["clone", "--quiet", "origin.git", "admin"]);
        git(
            &root.join("admin"),
            &["remote", "set-url", "origin", "../origin.git"],
        );
        let data = tempfile::Builder::new()
            .prefix("m")
            .tempdir_in("/tmp")
            .unwrap();
        let setup = Self {
            dir,
            data,
            mysql: mysql.to_path_buf(),
            path: format!("{}:{PATH}", mysql.display()),
            extra: Vec::new(),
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

    fn data_home(&self) -> PathBuf {
        self.data.path().canonicalize().unwrap()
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
            .env("XDG_DATA_HOME", self.data_home())
            .env("MXV_ROOT", root.join("workspaces"))
            .envs(self.extra.iter().map(|(name, value)| (name, value)))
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

    /// Runs `mxv up` of the workspace `name` and asserts that it succeeds.
    fn up(&self, name: &str) {
        let (exit, document) = self.json(&["up", "-w", name]);
        let log = document["fields"]["log"]
            .as_str()
            .and_then(|log| fs::read_to_string(log).ok())
            .unwrap_or_default();
        assert_eq!(exit, 0, "{document}\n{log}");
    }

    /// Runs `mxv up` of the workspace `name`, asserts that it succeeds, and
    /// returns its standard error.
    fn up_stderr(&self, name: &str) -> String {
        let output = self
            .command(&["up", "-w", name])
            .arg("--json")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            output.status.success(),
            "{}{stderr}",
            String::from_utf8_lossy(&output.stdout)
        );
        stderr
    }

    /// Returns the variables that the process of the workspace `name` saved
    /// in `file` of its checkout, by name.
    fn saved(&self, name: &str, file: &str) -> Vec<(String, String)> {
        fs::read_to_string(self.checkout(name).join(file))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(variable, value)| (variable.to_owned(), value.to_owned()))
            .collect()
    }

    /// Returns the one directory of service data, which holds the server.
    fn service_data(&self) -> PathBuf {
        let services = self.data_home().join("mxv/services");
        let mut dirs: Vec<PathBuf> = fs::read_dir(&services)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(dirs.len(), 1, "{dirs:?}");
        dirs.remove(0)
    }

    /// Runs the host's `mysql` with `args`, no option file, no login file
    /// and no client variable.
    fn client(&self) -> std::process::Command {
        let mut command = std::process::Command::new(self.mysql.join("mysql"));
        command
            .arg("--no-defaults")
            .env_clear()
            .env("PATH", PATH)
            .env("MYSQL_TEST_LOGIN_FILE", self.root().join("no-login-file"));
        command
    }

    /// Runs `sql` as the account of `url` against its database, and returns
    /// whether it succeeded with its output, or with its output and errors
    /// when it failed.
    fn sql(&self, url: &Url, sql: &str) -> (bool, String) {
        let output = self
            .client()
            .args(url.args())
            .args(["--batch", "--skip-column-names", "-e", sql])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if output.status.success() {
            (true, stdout)
        } else {
            (
                false,
                format!("{stdout}{}", String::from_utf8_lossy(&output.stderr)),
            )
        }
    }
}

impl Drop for Setup {
    /// Stops each workspace, then sends SIGKILL to the group of every
    /// process whose command line names a temporary directory.
    fn drop(&mut self) {
        let (_, listed) = self.json(&["list"]);
        for row in listed["data"].as_array().cloned().unwrap_or_default() {
            let _ = self.json(&["down", "-w", row["name"].as_str().unwrap_or_default()]);
        }
        let marks = [
            self.root().display().to_string(),
            self.data_home().display().to_string(),
        ];
        let Ok(table) = std::process::Command::new("ps")
            .args(["-A", "-o", "pgid=,command="])
            .env("PATH", PATH)
            .output()
        else {
            return;
        };
        for line in String::from_utf8_lossy(&table.stdout).lines() {
            if let Some(group) = line.split_whitespace().next()
                && marks.iter().any(|mark| line.contains(mark))
            {
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", "--", &format!("-{group}")])
                    .env("PATH", PATH)
                    .output();
            }
        }
    }
}

/// The parts of a `mysql://` URL.
#[derive(Debug)]
struct Url {
    account: String,
    password: String,
    port: String,
    database: String,
}

impl Url {
    /// Parses `mysql://<account>:<password>@127.0.0.1:<port>/<database>`.
    fn parse(text: &str) -> Self {
        let rest = text
            .strip_prefix("mysql://")
            .unwrap_or_else(|| panic!("{text}"));
        let (login, rest) = rest.split_once('@').unwrap();
        let (account, password) = login.split_once(':').unwrap();
        let (address, database) = rest.split_once('/').unwrap();
        let (host, port) = address.split_once(':').unwrap();
        assert_eq!(host, "127.0.0.1", "{text}");
        Self {
            account: account.to_owned(),
            password: password.to_owned(),
            port: port.to_owned(),
            database: database.to_owned(),
        }
    }

    /// Returns the client's arguments that log in as the URL's account.
    fn args(&self) -> Vec<String> {
        vec![
            "--protocol=TCP".to_owned(),
            "--host=127.0.0.1".to_owned(),
            format!("--port={}", self.port),
            format!("--user={}", self.account),
            format!("--password={}", self.password),
            "--connect-timeout=10".to_owned(),
            self.database.clone(),
        ]
    }

    /// Returns the URL with another database.
    fn with_database(&self, database: &str) -> Self {
        Self {
            database: database.to_owned(),
            ..Self::parse(&format!(
                "mysql://{}:{}@127.0.0.1:{}/x",
                self.account, self.password, self.port
            ))
        }
    }
}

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

/// Returns the manifest section of the process `name`, which saves its
/// environment in `<name>.env`, needs `needs` and then waits.
fn saving_process(name: &str, needs: &[&str]) -> String {
    let needs: Vec<String> = needs.iter().map(|need| toml_string(need)).collect();
    let script = format!(
        "set -e\nenv | sort > {name}.env\necho checked\ntrap 'exit 0' TERM\nsleep 600 & wait"
    );
    format!(
        "[processes.{name}]\nargv = [\"sh\", \"-c\", {script}]\nneeds = [{needs}]\nready = {{ log = \"^checked$\", timeout_seconds = 120 }}\n\n",
        script = toml_string(&script),
        needs = needs.join(", ")
    )
}

/// Returns the section of the mysql service `name`, which binds its URL to
/// `variable` and its database to `<variable>_NAME`.
fn service(name: &str, variable: &str) -> String {
    format!(
        "[service.{name}]\nkind = \"mysql\"\nenv = {{ {variable} = \"{{url}}\", {variable}_NAME = \"{{database}}\" }}\n\n"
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

/// The manifest of one mysql service `db` that the process `web` needs.
fn one_service() -> String {
    format!(
        "{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"])
    )
}

#[test]
fn a_process_receives_its_own_account_and_reaches_the_checkouts_database() {
    let Some(mysql) =
        mysql_directory("a_process_receives_its_own_account_and_reaches_the_checkouts_database")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-1", &one_service());
    setup.up("mxvtest-my-1");
    let saved = setup.saved("mxvtest-my-1", "web.env");
    assert_eq!(value(&saved, "DATABASE_URL_NAME"), "app-db");
    let url = Url::parse(value(&saved, "DATABASE_URL"));
    assert_eq!(url.account, "app-web.app-db");
    assert_eq!(url.database, "app-db");
    let (ok, output) = setup.sql(
        &url,
        "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (7); SELECT id FROM notes;",
    );
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "7");
    // `show` names the database and hides the account and its password.
    let (exit, shown) = setup.json(&["show", "mxvtest-my-1", "--long"]);
    assert_eq!(exit, 0, "{shown}");
    let db = &shown["data"][0]["services"]["db"];
    assert_eq!(
        db["DATABASE_URL"],
        format!("mysql://<role>:<password>@127.0.0.1:{}/app-db", url.port).as_str(),
        "{shown}"
    );
    assert_eq!(db["DATABASE_URL_NAME"], "app-db", "{shown}");
    assert!(!shown.to_string().contains(&url.password), "{shown}");
}

#[test]
fn the_run_directory_is_0700_and_its_password_files_are_0600() {
    let Some(mysql) = mysql_directory("the_run_directory_is_0700_and_its_password_files_are_0600")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-2", &one_service());
    setup.up("mxvtest-my-2");
    let run = setup.service_data().join("mysql.run");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&run), 0o700);
    assert_eq!(mode(&run.join("init.sql")), 0o600);
    assert!(
        !run.join("client.cnf").exists(),
        "the provisioning deletes its option file when it ends"
    );
    assert!(!run.join("no-login-file").exists());
}

/// Returns the text of every file below `dir`.
fn texts(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(texts(&path));
        } else if let Ok(bytes) = fs::read(&path) {
            found.push((path, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    found
}

#[test]
fn no_password_is_on_a_command_line_or_in_a_log() {
    let Some(mysql) = mysql_directory("no_password_is_on_a_command_line_or_in_a_log") else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-3", &one_service());
    setup.up("mxvtest-my-3");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-3", "web.env"),
        "DATABASE_URL",
    ))
    .password;
    let init = fs::read_to_string(setup.service_data().join("mysql.run/init.sql")).unwrap();
    let admin = init
        .split("IDENTIFIED BY '")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .unwrap()
        .to_owned();
    assert_eq!(admin.len(), 64, "{init}");
    for (path, text) in texts(&setup.root().join("state")) {
        for password in [&web, &admin] {
            assert!(
                !text.contains(password.as_str()),
                "{} holds a password",
                path.display()
            );
        }
    }
    let table = std::process::Command::new("ps")
        .args(["-A", "-ww", "-o", "command="])
        .env("PATH", PATH)
        .output()
        .unwrap();
    let table = String::from_utf8_lossy(&table.stdout);
    assert!(table.contains("--init-file="), "mysqld runs: {table}");
    assert!(!table.contains(&web) && !table.contains(&admin));
}

/// Returns a TCP listener on 127.0.0.1 that accepts nothing on its own.
fn trap() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

/// Reports whether `listener` received a connection.
fn reached(listener: &TcpListener) -> bool {
    listener.accept().is_ok()
}

#[test]
fn a_hostile_mylogin_cnf_does_not_redirect_mxv_provision() {
    let Some(mysql) = mysql_directory("a_hostile_mylogin_cnf_does_not_redirect_mxv_provision")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let listener = trap();
    let port = listener.local_addr().unwrap().port().to_string();
    let made = std::process::Command::new(mysql.join("mysql_config_editor"))
        .args([
            "set",
            "--login-path=client",
            "--host=127.0.0.1",
            "--port",
            &port,
            "--user=mxv-admin",
        ])
        .env_clear()
        .env("PATH", PATH)
        .env("HOME", setup.root())
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    assert!(setup.root().join(".mylogin.cnf").is_file());
    setup.workspace("mxvtest-my-4", &one_service());
    setup.up("mxvtest-my-4");
    assert!(
        !reached(&listener),
        "the provisioning connected to the login file's host"
    );
}

#[test]
fn mxv_provision_without_a_login_file_reaches_the_workspace_server() {
    let Some(mysql) =
        mysql_directory("mxv_provision_without_a_login_file_reaches_the_workspace_server")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-5", &one_service());
    setup.up("mxvtest-my-5");
    let url = Url::parse(value(
        &setup.saved("mxvtest-my-5", "web.env"),
        "DATABASE_URL",
    ));
    assert!(setup.sql(&url, "SELECT 1").0);
}

#[test]
fn a_hostile_mysql_host_does_not_redirect_mxv_provision() {
    let Some(mysql) = mysql_directory("a_hostile_mysql_host_does_not_redirect_mxv_provision")
    else {
        return;
    };
    let mut setup = Setup::new(&mysql);
    let listener = trap();
    let port = listener.local_addr().unwrap().port().to_string();
    setup.extra = vec![
        ("MYSQL_HOST".to_owned(), "127.0.0.1".to_owned()),
        ("MYSQL_TCP_PORT".to_owned(), port),
        (
            "MYSQL_UNIX_PORT".to_owned(),
            "/nonexistent/mysqld.sock".to_owned(),
        ),
        ("MYSQL_PWD".to_owned(), "from-the-caller".to_owned()),
    ];
    setup.workspace("mxvtest-my-6", &one_service());
    setup.up("mxvtest-my-6");
    assert!(
        !reached(&listener),
        "the provisioning connected to MYSQL_HOST"
    );
}

#[test]
fn mxv_provision_without_mysql_variables_reaches_the_workspace_server() {
    let Some(mysql) =
        mysql_directory("mxv_provision_without_mysql_variables_reaches_the_workspace_server")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-7", &one_service());
    setup.up("mxvtest-my-7");
    let saved = setup.saved("mxvtest-my-7", "web.env");
    assert!(
        saved.iter().all(|(name, _)| !name.starts_with("MYSQL_")),
        "{saved:?}"
    );
}

#[test]
fn an_account_of_api_underscore_db_cannot_open_api_dash_db() {
    let Some(mysql) = mysql_directory("an_account_of_api_underscore_db_cannot_open_api_dash_db")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let manifest = format!(
        "{}{}{}{}",
        service("api_db", "UNDERSCORE_URL"),
        service("api-db", "DASH_URL"),
        saving_process("web", &["api_db"]),
        saving_process("worker", &["api-db"])
    );
    setup.workspace("mxvtest-my-8", &manifest);
    setup.up("mxvtest-my-8");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-8", "web.env"),
        "UNDERSCORE_URL",
    ));
    assert_eq!(web.database, "app-api_db");
    let (ok, output) = setup.sql(&web, "CREATE TABLE t (id INT)");
    assert!(ok, "{output}");
    let (ok, output) = setup.sql(&web.with_database("app-api-db"), "SELECT 1");
    assert!(!ok, "the account of app-api_db opened app-api-db: {output}");
    let worker = Url::parse(value(
        &setup.saved("mxvtest-my-8", "worker.env"),
        "DASH_URL",
    ));
    assert!(setup.sql(&worker, "SELECT 1").0);
}

#[test]
fn a_need_cannot_grant_another_account_access() {
    let Some(mysql) = mysql_directory("a_need_cannot_grant_another_account_access") else {
        return;
    };
    let setup = Setup::new(&mysql);
    let manifest = format!(
        "{}{}{}{}",
        service("db", "DATABASE_URL"),
        service("audit", "AUDIT_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["audit"])
    );
    setup.workspace("mxvtest-my-9", &manifest);
    setup.up("mxvtest-my-9");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-9", "web.env"),
        "DATABASE_URL",
    ));
    let worker = Url::parse(value(
        &setup.saved("mxvtest-my-9", "worker.env"),
        "AUDIT_URL",
    ));
    let (ok, output) = setup.sql(
        &web,
        &format!(
            "GRANT SELECT ON `app-db`.* TO '{}'@'127.0.0.1'",
            worker.account
        ),
    );
    assert!(!ok, "web granted access: {output}");
    let (ok, _) = setup.sql(&worker.with_database("app-db"), "SELECT 1");
    assert!(!ok, "worker opened web's database");
}

/// Starts a session as the account of `url` that waits, and returns it.
fn session(setup: &Setup, url: &Url) -> Child {
    setup
        .client()
        .args(url.args())
        .args(["--batch", "-e", "SELECT SLEEP(600)"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Waits at most 30 seconds for `child` to exit, and reports whether it
/// did.
fn exits(child: &mut Child) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    false
}

#[test]
fn a_unit_that_loses_its_need_is_disconnected_and_cannot_log_in_again() {
    let Some(mysql) =
        mysql_directory("a_unit_that_loses_its_need_is_disconnected_and_cannot_log_in_again")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let both = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    setup.workspace("mxvtest-my-10", &both);
    setup.up("mxvtest-my-10");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-10", "web.env"),
        "DATABASE_URL",
    ));
    let worker = Url::parse(value(
        &setup.saved("mxvtest-my-10", "worker.env"),
        "DATABASE_URL",
    ));
    assert!(
        setup
            .sql(
                &web,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (1)"
            )
            .0
    );
    let mut lost = session(&setup, &web);
    let mut kept = session(&setup, &worker);
    std::thread::sleep(Duration::from_secs(2));
    let without = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[]),
        saving_process("worker", &["db"])
    );
    fs::write(setup.checkout("mxvtest-my-10").join("mxv.toml"), without).unwrap();
    setup.up("mxvtest-my-10");
    assert!(exits(&mut lost), "web's session is still open");
    assert!(kept.try_wait().unwrap().is_none(), "worker's session ended");
    let _ = kept.kill();
    let (ok, output) = setup.sql(&web, "SELECT 1");
    assert!(!ok, "web logged in again: {output}");
    let (ok, output) = setup.sql(&worker, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "1");
}

#[test]
fn an_account_that_defines_a_trigger_stays_locked_and_the_trigger_still_fires() {
    let Some(mysql) = mysql_directory(
        "an_account_that_defines_a_trigger_stays_locked_and_the_trigger_still_fires",
    ) else {
        return;
    };
    let setup = Setup::new(&mysql);
    let both = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    setup.workspace("mxvtest-my-11", &both);
    setup.up("mxvtest-my-11");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-11", "web.env"),
        "DATABASE_URL",
    ));
    let worker = Url::parse(value(
        &setup.saved("mxvtest-my-11", "worker.env"),
        "DATABASE_URL",
    ));
    let (ok, output) = setup.sql(
        &web,
        "CREATE TABLE notes (id INT); CREATE TABLE seen (id INT); CREATE TRIGGER copy AFTER INSERT ON notes FOR EACH ROW INSERT INTO seen VALUES (NEW.id)",
    );
    assert!(ok, "{output}");
    let without = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[]),
        saving_process("worker", &["db"])
    );
    fs::write(setup.checkout("mxvtest-my-11").join("mxv.toml"), without).unwrap();
    setup.up("mxvtest-my-11");
    let (ok, output) = setup.sql(&web, "SELECT 1");
    assert!(!ok, "web logged in again: {output}");
    assert!(
        output.contains("locked"),
        "the account is kept locked: {output}"
    );
    let (ok, output) = setup.sql(&worker, "INSERT INTO notes VALUES (5); SELECT id FROM seen");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "5");
}

#[test]
fn an_account_that_defines_nothing_is_dropped() {
    let Some(mysql) = mysql_directory("an_account_that_defines_nothing_is_dropped") else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-12", &one_service());
    setup.up("mxvtest-my-12");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-12", "web.env"),
        "DATABASE_URL",
    ));
    let without = format!(
        "{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[])
    );
    fs::write(setup.checkout("mxvtest-my-12").join("mxv.toml"), without).unwrap();
    setup.up("mxvtest-my-12");
    let (ok, output) = setup.sql(&web, "SELECT 1");
    assert!(!ok);
    assert!(
        output.contains("Access denied"),
        "the account is gone: {output}"
    );
}

#[test]
fn a_need_added_back_reads_the_kept_data() {
    let Some(mysql) = mysql_directory("a_need_added_back_reads_the_kept_data") else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-13", &one_service());
    setup.up("mxvtest-my-13");
    let web = Url::parse(value(
        &setup.saved("mxvtest-my-13", "web.env"),
        "DATABASE_URL",
    ));
    assert!(
        setup
            .sql(
                &web,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (3)"
            )
            .0
    );
    let manifest = setup.checkout("mxvtest-my-13").join("mxv.toml");
    fs::write(
        &manifest,
        format!(
            "{}{}",
            service("db", "DATABASE_URL"),
            saving_process("web", &[])
        ),
    )
    .unwrap();
    setup.up("mxvtest-my-13");
    fs::write(&manifest, one_service()).unwrap();
    setup.up("mxvtest-my-13");
    let (ok, output) = setup.sql(&web, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "3");
}

#[test]
fn add_of_a_second_checkout_keeps_the_first_checkouts_database_account_and_rows() {
    let Some(mysql) = mysql_directory(
        "add_of_a_second_checkout_keeps_the_first_checkouts_database_account_and_rows",
    ) else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-14", &one_service());
    setup.up("mxvtest-my-14");
    let first = Url::parse(value(
        &setup.saved("mxvtest-my-14", "web.env"),
        "DATABASE_URL",
    ));
    assert!(
        setup
            .sql(
                &first,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (50)"
            )
            .0
    );
    let (exit, document) = setup.json(&["down", "-w", "mxvtest-my-14"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["add", "-w", "mxvtest-my-14", "--repo", "admin"]);
    assert_eq!(exit, 0, "{document}");
    let admin = setup.root().join("workspaces/mxvtest-my-14/admin");
    fs::write(admin.join("mxv.toml"), one_service()).unwrap();
    setup.up("mxvtest-my-14");
    let again = Url::parse(value(
        &setup.saved("mxvtest-my-14", "web.env"),
        "DATABASE_URL",
    ));
    assert_eq!(again.account, first.account);
    assert_eq!(again.database, "app-db");
    let (ok, output) = setup.sql(&again, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "50");
    let saved: Vec<(String, String)> = fs::read_to_string(admin.join("web.env"))
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(variable, value)| (variable.to_owned(), value.to_owned()))
        .collect();
    let second = Url::parse(value(&saved, "DATABASE_URL"));
    assert_eq!(
        (second.account.as_str(), second.database.as_str()),
        ("admin-web.admin-db", "admin-db")
    );
    let (ok, output) = setup.sql(&second, "SHOW TABLES");
    assert!(ok, "{output}");
    assert!(output.trim().is_empty(), "admin-db is empty: {output}");
}

#[test]
fn a_socket_path_over_103_bytes_refuses_before_anything_starts() {
    let Some(mysql) =
        mysql_directory("a_socket_path_over_103_bytes_refuses_before_anything_starts")
    else {
        return;
    };
    let mut setup = Setup::new(&mysql);
    let long = setup.data_home().join("a".repeat(60));
    fs::create_dir_all(&long).unwrap();
    setup.extra = vec![("XDG_DATA_HOME".to_owned(), long.display().to_string())];
    setup.workspace("mxvtest-my-15", &one_service());
    let (exit, document) = setup.json(&["up", "-w", "mxvtest-my-15"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::mysql::socket_path", "{document}");
    let text = document.to_string();
    assert!(
        text.contains("more than the 103 that macOS allows"),
        "{document}"
    );
    assert!(!setup.checkout("mxvtest-my-15").join("web.env").exists());
}

#[test]
fn remove_deletes_the_mysql_data_and_archive_keeps_it() {
    let Some(mysql) = mysql_directory("remove_deletes_the_mysql_data_and_archive_keeps_it") else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-16";
    setup.workspace(name, &one_service());
    setup.up(name);
    let url = Url::parse(value(&setup.saved(name, "web.env"), "DATABASE_URL"));
    assert!(
        setup
            .sql(
                &url,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (8)"
            )
            .0
    );
    let data = setup.service_data();
    assert!(data.join("mysql").is_dir());

    // An archive stops the server and keeps its data, and the restored
    // workspace reads the row again.
    let (exit, document) = setup.json(&["archive", "-w", name, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(data.join("mysql").is_dir());
    let (exit, document) = setup.json(&["restore", name, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    setup.up(name);
    let url = Url::parse(value(&setup.saved(name, "web.env"), "DATABASE_URL"));
    let (ok, output) = setup.sql(&url, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "8");

    let (exit, document) = setup.json(&["remove", name, "--force", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!data.exists(), "remove deletes the service data");
}

#[test]
fn a_service_named_after_a_mysql_schema_is_refused_with_a_rename() {
    // A checkout's own file prefixes its databases, so only a workspace
    // manifest names a database after its service alone.
    let setup = Setup::new(Path::new("/nonexistent"));
    // mxv copies a workspace manifest only from outside every git work
    // tree, and the data home lies in /tmp.
    let file = setup.data_home().join("shop.toml");
    fs::write(&file, service("sys", "DATABASE_URL")).unwrap();
    let file = file.display().to_string();
    let args = [
        "new",
        "mxvtest-my-sys",
        "--repo",
        "app",
        "--manifest",
        &file,
    ];
    let (exit, document) = setup.json(&args);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["up", "-w", "mxvtest-my-sys"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::invalid", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("one of MySQL's own schemas"), "{document}");
    let hint = document["recovery"]["repair"].as_str().unwrap();
    assert!(
        hint.starts_with("rename the mysql service `sys` in "),
        "{document}"
    );
}

#[test]
fn a_checkouts_database_over_64_bytes_is_refused_with_a_shorter_folder() {
    let setup = Setup::new(Path::new("/nonexistent"));
    let folder = "a".repeat(62);
    let (exit, document) =
        setup.json(&["new", "mxvtest-my-long", "--repo", "app", "--as", &folder]);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup
        .root()
        .join("workspaces/mxvtest-my-long")
        .join(&folder);
    fs::write(checkout.join("mxv.toml"), service("db", "DATABASE_URL")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", "mxvtest-my-long"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::invalid", "{document}");
    assert!(
        document["message"]
            .as_str()
            .unwrap()
            .contains("more than MySQL's limit of 64"),
        "{document}"
    );
    assert!(
        document["recovery"]["text"]
            .as_str()
            .unwrap()
            .contains("--as"),
        "{document}"
    );
}

#[test]
fn two_workspaces_get_separate_servers_and_neither_reaches_the_others_rows() {
    let Some(mysql) = mysql_directory("two_workspaces_get_separate_servers") else {
        return;
    };
    let setup = Setup::new(&mysql);
    setup.workspace("mxvtest-my-a", &one_service());
    setup.workspace("mxvtest-my-b", &one_service());
    setup.up("mxvtest-my-a");
    setup.up("mxvtest-my-b");
    let a = Url::parse(value(
        &setup.saved("mxvtest-my-a", "web.env"),
        "DATABASE_URL",
    ));
    let b = Url::parse(value(
        &setup.saved("mxvtest-my-b", "web.env"),
        "DATABASE_URL",
    ));
    assert_ne!(a.port, b.port);
    assert_ne!(a.password, b.password, "each workspace has its own secret");
    assert!(
        setup
            .sql(
                &a,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (1)"
            )
            .0
    );
    let (ok, output) = setup.sql(&b, "SELECT id FROM notes");
    assert!(!ok, "b read a's rows: {output}");
    let crossed = Url {
        port: b.port.clone(),
        ..Url::parse(value(
            &setup.saved("mxvtest-my-a", "web.env"),
            "DATABASE_URL",
        ))
    };
    assert!(
        !setup.sql(&crossed, "SELECT 1").0,
        "a's password opened b's server"
    );
}

/// Returns the text of every log of `mxv-provision` below the state
/// directory.
fn provision_logs(setup: &Setup) -> String {
    texts(&setup.root().join("state/mxv/phase/logs"))
        .into_iter()
        .filter(|(path, _)| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("mxv-provision"))
        })
        .map(|(_, text)| text)
        .collect()
}

#[test]
fn a_provisioning_run_that_ends_a_session_logs_no_mysql_error() {
    let Some(mysql) = mysql_directory("a_provisioning_run_that_ends_a_session_logs_no_mysql_error")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-quiet";
    let both = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    setup.workspace(name, &both);
    setup.up(name);
    let web = Url::parse(value(&setup.saved(name, "web.env"), "DATABASE_URL"));
    let mut lost = session(&setup, &web);
    std::thread::sleep(Duration::from_secs(2));
    let without = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[]),
        saving_process("worker", &["db"])
    );
    fs::write(setup.checkout(name).join("mxv.toml"), without).unwrap();
    setup.up(name);
    assert!(exits(&mut lost), "web's session is still open");
    let logs = provision_logs(&setup);
    assert!(logs.contains("and their accounts exist"), "{logs}");
    // MySQL's own threads, such as the event scheduler, are no sessions to
    // end, and KILL refuses them with ERROR 1094.
    assert!(!logs.contains("ERROR"), "{logs}");
}

/// Writes a fake `mysqld` into `dir` that prints MySQL 9.7.4's version,
/// makes the data directory when asked to initialise, and otherwise exits
/// with 3 before it is ready, with a fake `mysql` beside it.
fn exiting_mysqld(dir: &Path) {
    let write = |name: &str, body: &str| {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    write("mysql", "echo 'mysql  Ver 9.7.4 for macos15 on arm64'");
    write(
        "mysqld",
        "if [ \"$*\" = --version ]; then echo 'mysqld  Ver 9.7.4 for macos15 on arm64 (MySQL Community Server - GPL)'; exit 0; fi\nfor word in \"$@\"; do case \"$word\" in --datadir=*) data=\"${word#--datadir=}\";; esac; done\ncase \"$*\" in *--initialize-insecure*) mkdir -p \"$data\" && echo made > \"$data/ibdata1\"; exit 0;; esac\necho 'fake server stops'\nexit 3",
    );
}

#[test]
fn a_mysqld_that_exits_before_it_is_ready_fails_up_and_names_its_log() {
    let bin = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    exiting_mysqld(bin.path());
    let setup = Setup::new(bin.path());
    let name = "mxvtest-my-exits";
    setup.workspace(name, &one_service());
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    assert_eq!(document["fields"]["process"], "mxv-mysql", "{document}");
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

    // The init file stays, mode 0600, and the next start writes it again.
    let init = setup.service_data().join("mysql.run/init.sql");
    let mode = fs::metadata(&init).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    fs::write(&init, "left by an earlier start\n").unwrap();
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    let written = fs::read_to_string(&init).unwrap();
    assert!(
        written.starts_with("CREATE USER IF NOT EXISTS 'mxv-admin'"),
        "{written}"
    );
    assert_eq!(
        fs::metadata(&init).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_mysql_service_added_back_revokes_before_it_creates() {
    let Some(mysql) = mysql_directory("a_mysql_service_added_back_revokes_before_it_creates")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-back";
    let both = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    setup.workspace(name, &both);
    setup.up(name);
    let web = Url::parse(value(&setup.saved(name, "web.env"), "DATABASE_URL"));
    let worker = Url::parse(value(&setup.saved(name, "worker.env"), "DATABASE_URL"));
    assert!(
        setup
            .sql(
                &web,
                "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (4)"
            )
            .0
    );

    // The last mysql service goes, so no plan holds mxv-mysql, and after a
    // down it stays stopped with every account still granted.
    let manifest = setup.checkout(name).join("mxv.toml");
    fs::write(
        &manifest,
        format!(
            "{}{}",
            saving_process("web", &[]),
            saving_process("worker", &[])
        ),
    )
    .unwrap();
    setup.up(name);
    // up leaves running a unit that the manifest dropped, as it leaves
    // every such unit, so mxv-mysql still answers until a down.
    assert!(setup.sql(&worker, "SELECT 1").0, "up stopped mxv-mysql");
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    setup.up(name);
    assert!(
        !setup.sql(&worker, "SELECT 1").0,
        "up started mxv-mysql with no mysql service"
    );

    // The service comes back for worker alone, and the first run takes
    // web's account away before it creates anything.
    fs::write(
        &manifest,
        format!(
            "{}{}{}",
            service("db", "DATABASE_URL"),
            saving_process("web", &[]),
            saving_process("worker", &["db"])
        ),
    )
    .unwrap();
    setup.up(name);
    // The ledger dropped the port while no service held it, so the server
    // listens on the port that worker's new URL names.
    let worker = Url::parse(value(&setup.saved(name, "worker.env"), "DATABASE_URL"));
    let web = Url {
        port: worker.port.clone(),
        ..web
    };
    let (ok, output) = setup.sql(&web, "SELECT 1");
    assert!(!ok, "web logged in again: {output}");
    assert!(
        output.contains("Access denied"),
        "web's account is gone: {output}"
    );
    let (ok, output) = setup.sql(&worker, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "4");
}

/// Returns the variables that a process saved in the file `env` of the
/// checkout `checkout` of the workspace `name`, by name.
fn saved_in(setup: &Setup, name: &str, checkout: &str, env: &str) -> Vec<(String, String)> {
    let file = setup
        .root()
        .join("workspaces")
        .join(name)
        .join(checkout)
        .join(env);
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(variable, value)| (variable.to_owned(), value.to_owned()))
        .collect()
}

#[test]
fn two_checkouts_that_each_declare_db_get_two_databases() {
    let Some(mysql) = mysql_directory("two_checkouts_that_each_declare_db_get_two_databases")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-17";
    let (exit, document) = setup.json(&["new", name, "--repo", "app", "--repo", "admin"]);
    assert_eq!(exit, 0, "{document}");
    let workspace = setup.root().join("workspaces").join(name);
    for checkout in ["app", "admin"] {
        fs::write(workspace.join(checkout).join("mxv.toml"), one_service()).unwrap();
    }
    setup.up(name);
    let app = Url::parse(value(
        &saved_in(&setup, name, "app", "web.env"),
        "DATABASE_URL",
    ));
    let admin = Url::parse(value(
        &saved_in(&setup, name, "admin", "web.env"),
        "DATABASE_URL",
    ));
    assert_eq!(
        (app.account.as_str(), app.database.as_str()),
        ("app-web.app-db", "app-db")
    );
    assert_eq!(
        (admin.account.as_str(), admin.database.as_str()),
        ("admin-web.admin-db", "admin-db")
    );
    let (ok, output) = setup.sql(
        &app,
        "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (17)",
    );
    assert!(ok, "{output}");
    let (ok, output) = setup.sql(&admin, "SHOW TABLES");
    assert!(ok, "{output}");
    assert!(output.trim().is_empty(), "admin-db is empty: {output}");
    let (ok, output) = setup.sql(&admin.with_database("app-db"), "SELECT 1");
    assert!(!ok, "admin's account opened app-db: {output}");
}

#[test]
fn a_mysql_service_of_the_workspace_manifest_is_shared() {
    let Some(mysql) = mysql_directory("a_mysql_service_of_the_workspace_manifest_is_shared") else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-18";
    // mxv copies a workspace manifest only from outside every git work
    // tree, and the data home lies in /tmp.
    let file = setup.data_home().join("shared.toml");
    let manifest = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("first", &["db"]).replace("argv = ", "cwd = \"app\"\nargv = "),
        saving_process("second", &["db"]).replace("argv = ", "cwd = \"admin\"\nargv = "),
    );
    fs::write(&file, manifest).unwrap();
    let file = file.display().to_string();
    let args = [
        "new",
        name,
        "--repo",
        "app",
        "--repo",
        "admin",
        "--manifest",
        &file,
    ];
    let (exit, document) = setup.json(&args);
    assert_eq!(exit, 0, "{document}");
    setup.up(name);
    let first = saved_in(&setup, name, "app", "first.env");
    let second = saved_in(&setup, name, "admin", "second.env");
    assert_eq!(value(&first, "DATABASE_URL_NAME"), "db");
    assert_eq!(value(&second, "DATABASE_URL_NAME"), "db");
    let first = Url::parse(value(&first, "DATABASE_URL"));
    let second = Url::parse(value(&second, "DATABASE_URL"));
    assert_eq!(
        (first.account.as_str(), first.database.as_str()),
        ("first.db", "db")
    );
    assert_eq!(
        (second.account.as_str(), second.database.as_str()),
        ("second.db", "db")
    );
    let (ok, output) = setup.sql(
        &first,
        "CREATE TABLE notes (id INT); INSERT INTO notes VALUES (18)",
    );
    assert!(ok, "{output}");
    let (ok, output) = setup.sql(&second, "SELECT id FROM notes");
    assert!(ok, "{output}");
    assert_eq!(output.trim(), "18");
}

/// Starts the workspace `name` with the processes `web` and `worker`, which
/// both need `db`, makes `web` create the trigger `copy`, then takes away
/// `web`'s need and starts the workspace again. Returns the second `up`'s
/// standard error with the URLs of `web` and `worker`.
fn kept_trigger(setup: &Setup, name: &str) -> (String, Url, Url) {
    let both = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &["db"]),
        saving_process("worker", &["db"])
    );
    setup.workspace(name, &both);
    setup.up(name);
    let web = Url::parse(value(&setup.saved(name, "web.env"), "DATABASE_URL"));
    let worker = Url::parse(value(&setup.saved(name, "worker.env"), "DATABASE_URL"));
    let (ok, output) = setup.sql(
        &web,
        "CREATE TABLE notes (id INT); CREATE TABLE seen (id INT); CREATE TRIGGER copy AFTER INSERT ON notes FOR EACH ROW INSERT INTO seen VALUES (NEW.id)",
    );
    assert!(ok, "{output}");
    let without = format!(
        "{}{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[]),
        saving_process("worker", &["db"])
    );
    fs::write(setup.checkout(name).join("mxv.toml"), without).unwrap();
    let stderr = setup.up_stderr(name);
    (stderr, web, worker)
}

#[test]
fn up_and_the_provision_log_name_a_kept_account_and_its_trigger() {
    let Some(mysql) =
        mysql_directory("up_and_the_provision_log_name_a_kept_account_and_its_trigger")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let (stderr, web, _) = kept_trigger(&setup, "mxvtest-my-kept");
    let database = &web.database;
    let warning = format!(
        "warning: the MySQL account \"{}\" is no longer used but stays locked, because it owns the trigger \"{database}\".\"copy\", which still runs with its rights; drop it and the next `mxv-provision` run removes the account.",
        web.account
    );
    assert!(stderr.contains(&warning), "{stderr}");
    let logs = provision_logs(&setup);
    let line = format!(
        "mysql account \"{}\" is no longer used but stays locked, because it owns the trigger \"{database}\".\"copy\", which still runs with its rights; drop it and the next mxv-provision run removes the account",
        web.account
    );
    assert!(logs.contains(&line), "{logs}");
    let run = setup.service_data().join("mysql.run");
    assert!(!run.join("client.cnf").exists());
    let left: Vec<String> = fs::read_dir(&run)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("up-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

#[test]
fn up_names_no_kept_account_once_its_trigger_is_dropped() {
    let Some(mysql) = mysql_directory("up_names_no_kept_account_once_its_trigger_is_dropped")
    else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-unkept";
    let (stderr, _, worker) = kept_trigger(&setup, name);
    assert!(stderr.contains("stays locked"), "{stderr}");
    let (ok, output) = setup.sql(&worker, "DROP TRIGGER copy");
    assert!(ok, "{output}");
    // The account stays until a provisioning run drops it, and defines
    // nothing now, so `up` names it no longer.
    let stderr = setup.up_stderr(name);
    assert!(!stderr.contains("MySQL account"), "{stderr}");
}

#[test]
fn up_without_a_kept_account_prints_no_mysql_warning() {
    let Some(mysql) = mysql_directory("up_without_a_kept_account_prints_no_mysql_warning") else {
        return;
    };
    let setup = Setup::new(&mysql);
    let name = "mxvtest-my-nokept";
    setup.workspace(name, &one_service());
    let first = setup.up_stderr(name);
    assert!(!first.contains("MySQL account"), "{first}");
    let without = format!(
        "{}{}",
        service("db", "DATABASE_URL"),
        saving_process("web", &[])
    );
    fs::write(setup.checkout(name).join("mxv.toml"), without).unwrap();
    let second = setup.up_stderr(name);
    assert!(!second.contains("MySQL account"), "{second}");
}
