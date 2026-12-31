//! End-to-end tests of what `mxv up` and `mxv run` print when they wait for a
//! process that an earlier mxv started, and the wait fails. Each test kills
//! an mxv with `SIGKILL` while its process starts, runs mxv again, and checks
//! at its end that no process is left.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files that the code under test writes, listen on a port in place of another program, and start mxv as a child so that they can kill it"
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
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// The longest that a test waits for something to happen.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// The workspace of each test.
const NAME: &str = "triage";

/// A temporary directory with a repository, the XDG directories, a directory
/// of fake programs that is first on `PATH`, and one workspace.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    /// Creates the workspace [`NAME`] with `manifest` as its `mxv.toml`.
    fn new(manifest: &str) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = build_dir::test_dir();
        repository(&dir.path().canonicalize().unwrap());
        let setup = Self {
            dir,
            ports: PortBlock::claim(),
        };
        fs::create_dir_all(setup.root().join("config/mxv")).unwrap();
        fs::create_dir_all(setup.root().join("bin")).unwrap();
        fs::write(
            setup.root().join("config/mxv/config.toml"),
            setup.ports.config_line(),
        )
        .unwrap();
        let output = setup.mxv(&["new", NAME, "--repo", "app"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        fs::write(setup.checkout().join("mxv.toml"), manifest).unwrap();
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self) -> PathBuf {
        self.root().join("workspaces").join(NAME).join("app")
    }

    /// Returns the command `mxv <args>`.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"));
        command
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", format!("{}:{PATH}", root.join("bin").display()))
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
            .stdin(Stdio::null());
        command
    }

    fn mxv(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Returns the row of the unit `name` in `mxv status`.
    fn row(&self, name: &str) -> Value {
        let output = self.mxv(&["status", "-w", NAME, "--json"]);
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        status["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name} in {status}"))
            .clone()
    }

    /// Runs mxv with `args`, kills it with `SIGKILL` once its process has
    /// written the file `runs` into the checkout and `status` names it, and
    /// returns the id of the process `name`.
    fn cut_off(&self, args: &[&str], name: &str) -> u64 {
        let mut child = self
            .command(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + MOST_WAIT;
        let pid = loop {
            assert!(Instant::now() < deadline, "{name} never ran");
            if self.root().join("runs").exists()
                && let Some(pid) = self.row(name)["pid"].as_u64()
            {
                break pid;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        pid
    }

    /// Runs the `mxv down` that `shown` names for the unit `name`, and
    /// asserts that it stops the process `pid`, which ran until then.
    fn stops_as_printed(&self, shown: &str, name: &str, pid: u64) {
        let row = self.row(name);
        assert_eq!(row["pid"].as_u64(), Some(pid), "{row}");
        assert!(runs(pid), "{name} does not run");
        let line = format!("mxv down --workspace {NAME} {name}");
        assert!(shown.contains(&format!("`{line}`")), "{shown}");
        let words: Vec<&str> = line.split(' ').skip(1).collect();
        let output = self.mxv(&words);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!runs(pid), "{name} still runs");
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.mxv(&["down", "-w", NAME]);
    }
}

/// Reports whether the process `pid` runs.
fn runs(pid: u64) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Sends `SIGKILL` to the process `pid`.
fn kill(pid: u64) {
    let killed = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
}

/// Waits until `done` holds, and fails with `what` after [`MOST_WAIT`].
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + MOST_WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Returns what `output` wrote to standard error.
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Returns a manifest of the process `api`, which writes the file `runs`
/// outside its checkout and then runs `script`, with the lines `rest`.
fn api(script: &str, rest: &str) -> String {
    format!(
        "ports = [\"web\"]\n[processes.api]\nargv = [\"sh\", \"-c\", \"touch ../../../runs; {script}\"]\n{rest}\n"
    )
}

/// Asserts that `shown` gives the log before the `mxv down` that a person
/// decides on.
fn assert_log_comes_before_down(shown: &str) {
    let log = shown
        .find("`mxv logs --workspace triage api`")
        .unwrap_or_else(|| panic!("no log in {shown}"));
    let down = shown
        .find("`mxv down --workspace triage api`")
        .unwrap_or_else(|| panic!("no down in {shown}"));
    assert!(log < down, "{shown}");
}

#[test]
fn a_missed_log_check_of_a_process_from_a_cut_off_start_says_that_it_keeps_running() {
    let setup = Setup::new(&api(
        "exec sleep 300",
        "ready = { log = \"^ready$\", timeout_seconds = 2 }",
    ));
    let pid = setup.cut_off(&["up", "-w", NAME], "api");

    let output = setup.mxv(&["up", "-w", NAME]);

    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("mxv::process::not_ready"), "{shown}");
    assert!(
        shown.contains("within 2 seconds, and it keeps running"),
        "{shown}"
    );
    assert!(!shown.contains("mxv stopped"), "{shown}");
    assert!(
        shown.ends_with("\nmxv: api runs, and `mxv down --workspace triage api` stops it.\n"),
        "{shown}"
    );
    assert_log_comes_before_down(&shown);
    setup.stops_as_printed(&shown, "api", pid);
}

#[test]
fn a_missed_port_check_of_a_process_from_a_cut_off_start_says_that_it_keeps_running() {
    let setup = Setup::new(&api(
        "exec sleep 300",
        "ports = { PORT = \"web\" }\nlisten = \"web\"\nready = { timeout_seconds = 2 }",
    ));
    let pid = setup.cut_off(&["up", "-w", NAME], "api");

    let output = setup.mxv(&["up", "-w", NAME]);

    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("did not accept a connection on web")
            && shown.contains("within 2 seconds, and it keeps running"),
        "{shown}"
    );
    assert!(!shown.contains("mxv stopped"), "{shown}");
    assert_log_comes_before_down(&shown);
    setup.stops_as_printed(&shown, "api", pid);
}

#[test]
fn another_program_on_the_port_of_a_process_from_a_cut_off_start_leaves_it_running_and_says_so() {
    let setup = Setup::new(&api(
        "exec sleep 300",
        "ports = { PORT = \"web\" }\nlisten = \"web\"\nready = { timeout_seconds = 20 }",
    ));
    let pid = setup.cut_off(&["up", "-w", NAME], "api");
    let row = setup.row("api");
    let port: u16 = row["ports"][0]
        .as_str()
        .and_then(|port| port.strip_prefix("PORT="))
        .unwrap_or_else(|| panic!("{row}"))
        .parse()
        .unwrap();
    let holder = TcpListener::bind(("127.0.0.1", port)).unwrap();

    let output = setup.mxv(&["up", "-w", NAME]);

    drop(holder);
    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("mxv::process::foreign_listener"), "{shown}");
    assert!(shown.contains("api keeps running"), "{shown}");
    assert!(!shown.contains("mxv stopped"), "{shown}");
    setup.stops_as_printed(&shown, "api", pid);
}

#[test]
fn an_exit_during_the_wait_for_a_process_from_a_cut_off_start_names_no_signal_and_status_shows_the_code()
 {
    let setup = Setup::new(&api(
        "echo working; sleep 3; exit 7",
        "ready = { log = \"^ready$\", timeout_seconds = 20 }",
    ));
    let pid = setup.cut_off(&["up", "-w", NAME], "api");

    let output = setup.mxv(&["up", "-w", NAME]);
    // The first `mxv status` after the failure already shows the exit.
    let row = setup.row("api");

    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("mxv::process::exited"), "{shown}");
    assert!(
        shown.contains("the unit api ended before it was ready"),
        "{shown}"
    );
    assert!(!shown.contains("signal"), "{shown}");
    assert!(shown.contains("`mxv status --workspace triage`"), "{shown}");
    // This command may not know the secrets of a start that it did not make.
    assert!(!shown.contains("working"), "{shown}");
    assert!(
        shown.contains("`mxv logs --workspace triage api`"),
        "{shown}"
    );
    assert_eq!(row["state"], "exited", "{row}");
    assert_eq!(row["code"], 7, "{row}");
    assert!(!runs(pid));
}

#[test]
fn a_service_from_a_cut_off_run_that_exits_during_the_wait_runs_no_task_and_names_no_signal() {
    let setup = Setup::new(
        "[service.cache]\nkind = \"redis\"\n[tasks.check]\nargv = [\"touch\", \"ran\"]\ngate = false\nneeds = [\"cache\"]\n",
    );
    let fake = setup.root().join("bin/redis-server");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\nif [ \"$*\" = --version ]; then echo 'Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64'; exit 0; fi\ntouch '{}'\nsleep 3; exit 7\n",
            setup.root().join("runs").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let pid = setup.cut_off(&["run", "-w", NAME, "check"], "mxv-redis");

    let output = setup.mxv(&["run", "-w", NAME, "check"]);

    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("the unit mxv-redis ended before it was ready"),
        "{shown}"
    );
    assert!(!shown.contains("signal"), "{shown}");
    assert!(!setup.checkout().join("ran").exists());
    assert!(!runs(pid));
}

#[test]
fn the_printed_mxv_down_names_the_running_units_that_depend_on_the_process_and_stops_them_all() {
    let ready = |name: &str| format!("echo ready; touch ../../../{name}; exec sleep 300");
    let setup = Setup::new(&format!(
        "[processes.db]\nargv = [\"sh\", \"-c\", \". ./db.sh\"]\nready = {{ log = \"^ready$\", timeout_seconds = 3 }}\n[processes.web]\nargv = [\"sh\", \"-c\", \"{}\"]\nready = {{ log = \"^ready$\", timeout_seconds = 20 }}\ndepends_on = [\"db\"]\n",
        ready("web")
    ));
    let script = setup.checkout().join("db.sh");
    fs::write(&script, ready("db")).unwrap();
    let output = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let web = setup.row("web")["pid"].as_u64().unwrap();
    let first = setup.row("db")["pid"].as_u64().unwrap();
    // db ends while web runs, and its next start never becomes ready.
    fs::write(&script, "touch ../../../runs; exec sleep 300").unwrap();
    kill(first);
    wait_for("db still runs", || !runs(first));
    let db = setup.cut_off(&["up", "-w", NAME], "db");
    assert_ne!(db, first);

    let output = setup.mxv(&["up", "-w", NAME]);

    let shown = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("mxv::process::not_ready"), "{shown}");
    assert!(shown.contains("web, stop"), "{shown}");
    assert!(runs(db) && runs(web), "{shown}");
    let line = format!("mxv down --workspace {NAME} web db");
    assert!(shown.contains(&format!("`{line}`")), "{shown}");
    let words: Vec<&str> = line.split(' ').skip(1).collect();
    let output = setup.mxv(&words);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!runs(db) && !runs(web));
}
