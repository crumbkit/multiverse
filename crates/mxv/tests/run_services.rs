//! End-to-end tests of how `mxv run` starts the services whose variables a
//! task receives, and of how `mxv exec` names those that are stopped. Most
//! tests use a dynamodb service, which mxv serves itself, or a fake
//! `redis-server`, a shell script that the test puts on `PATH`, so they need
//! no program on the host. `mxv run` gets no grant here, because
//! `support/grants.rs` grants only for the verbs that start units.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files that they and the code under test write, and start mxv as a child so that they can signal it"
)]
#![expect(
    clippy::disallowed_types,
    reason = "a test holds the mxv that it started, so that it can signal it and read what it wrote"
)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/fake_postgres.rs"]
mod fake_postgres;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// The longest that a test waits for something to happen.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// The workspace of each test.
const NAME: &str = "triage";

/// A dynamodb service with one table.
const STORE: &str = "[service.store]\nkind = \"dynamodb\"\ntables.mxv-test-items = { hash = \"pk:S\" }\nenv = { STORE_TABLE = \"{table.mxv-test-items}\" }\n";

/// A redis service, which the fake `redis-server` serves.
const CACHE: &str = "[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";

/// The script of a task that asks DynamoDB for the table of [`STORE`] and
/// fails when it is not there.
const ASK_STORE: &str = r#"curl -sSf -o /dev/null -X POST "$AWS_ENDPOINT_URL_DYNAMODB" -H 'X-Amz-Date: 20260101T000000Z' -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0' -H 'X-Amz-Target: DynamoDB_20120810.DescribeTable' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"TableName\":\"$STORE_TABLE\"}" && echo reached"#;

/// The line of a run that starts the services of [`STORE`] for `check`.
const STARTS_STORE: &str = "mxv: starting mxv-services and mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n";

/// The line of a run that starts the services of [`CACHE`] for `check`.
const STARTS_CACHE: &str = "mxv: starting mxv-redis and mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n";

/// Returns the task `check`, which runs `script` and needs `needs`. It asks
/// deadband nothing, so mxv writes no line about the missing daemon.
fn check(script: &str, needs: &str) -> String {
    format!(
        "[tasks.check]\nargv = [\"sh\", \"-c\", {}]\ngate = false\nneeds = [{needs}]\n",
        serde_json::to_string(script).unwrap()
    )
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories, a directory of fake programs that is first on `PATH`, and
/// one workspace, which it stops when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    /// Creates the workspace [`NAME`] of the repository `app` with
    /// `manifest` as its checkout's `mxv.toml`.
    fn new(manifest: &str) -> Self {
        let setup = Self::of(&["--repo", "app"]);
        setup.write_manifest("app", manifest);
        setup
    }

    /// Creates the workspace [`NAME`] of the repositories `repos`.
    fn of(repos: &[&str]) -> Self {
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
        let mut args = vec!["new", NAME];
        args.extend(repos);
        setup.json(&args);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self, folder: &str) -> PathBuf {
        self.root().join("workspaces").join(NAME).join(folder)
    }

    fn write_manifest(&self, folder: &str, manifest: &str) {
        fs::write(self.checkout(folder).join("mxv.toml"), manifest).unwrap();
    }

    /// Puts the shell script `body` first on `PATH` as `program`.
    fn fake(&self, program: &str, body: &str) {
        let path = self.root().join("bin").join(program);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Puts a fake `redis-server` on `PATH`, which adds a line to
    /// `versions` for each question for its version and otherwise adds a
    /// line to `served` and runs `serve`.
    fn fake_redis(&self, serve: &str) {
        let root = self.root().display().to_string();
        self.fake(
            "redis-server",
            &format!(
                "if [ \"$*\" = --version ]; then echo asked >> '{root}/versions'; \
                 echo 'Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64'; exit 0; fi\n\
                 echo served >> '{root}/served'\n{serve}"
            ),
        );
    }

    /// Returns the number of lines in the file `name` that a fake program
    /// writes, which is 0 before it writes one.
    fn count(&self, name: &str) -> usize {
        fs::read_to_string(self.root().join(name))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// Returns `program` with the directory and the variables of each run of
    /// mxv.
    fn prepared(&self, program: &str) -> Command {
        let root = self.root();
        let mut command = Command::new(program);
        command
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

    /// Returns the command `mxv <args>`.
    fn mxv(&self, args: &[&str]) -> Command {
        grants::before(&self.root().join("state/mxv"), args);
        let mut command = self.prepared(env!("CARGO_BIN_EXE_mxv"));
        command.args(args);
        command
    }

    /// Runs `mxv run -w <NAME> check`.
    fn run(&self) -> Output {
        self.mxv(&["run", "-w", NAME, "check"]).output().unwrap()
    }

    /// Runs `mxv exec -w <NAME> --no-gate -- true` and returns what it wrote
    /// to standard error.
    fn exec_true(&self) -> String {
        let args = ["exec", "-w", NAME, "--no-gate", "--", "true"];
        let output = self.mxv(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        stderr(&output)
    }

    /// Runs `mxv <args> --json`, asserts that it succeeded, and returns the
    /// document.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.mxv(args).arg("--json").output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Returns the process id of the running unit `name`, or `None` when it
    /// does not run.
    fn pid(&self, name: &str) -> Option<u64> {
        // `status` exits with 1 when a unit has failed.
        let output = self
            .mxv(&["status", "-w", NAME, "--json"])
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        let row = status["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name} in {status}"));
        row["pid"].as_u64().filter(|_| row["state"] == "running")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.mxv(&["down", "-w", NAME]).output();
    }
}

/// The end of a fake `redis-server` that is ready and serves until it is
/// stopped.
const SERVES: &str = "echo 'Ready to accept connections'; exec sleep 600";

/// Returns what `output` wrote to standard error.
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Returns what `output` wrote to standard output.
fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// Waits until `ready` holds, and fails with `what` after [`MOST_WAIT`].
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + MOST_WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sends `SIGINT` to `child` alone, waits for it to end and returns how it
/// ended, with what it wrote.
fn interrupt(child: Child) -> Output {
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    child.wait_with_output().unwrap()
}

#[test]
fn a_task_that_needs_a_stopped_service_starts_it_and_reaches_it() {
    let setup = Setup::new(&format!("{STORE}{}", check(ASK_STORE, "\"store\"")));

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert_eq!(stderr(&output), STARTS_STORE);
    assert!(setup.pid("mxv-services").is_some());
}

#[test]
fn a_mise_task_starts_every_service_with_no_needs_declared() {
    let setup = Setup::new(&format!("{STORE}{CACHE}"));
    setup.fake_redis(SERVES);
    setup.fake(
        "mise",
        "if [ \"$1\" = tasks ]; then echo '[{\"name\":\"check\"}]'; else echo \"$CACHE_URL $STORE_TABLE\"; fi",
    );

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(stdout(&output).ends_with(" mxv-test-items\n"), "{output:?}");
    assert!(
        stderr(&output).contains("for the task \"check\"; the services run until"),
        "{output:?}"
    );
    assert!(setup.pid("mxv-services").is_some());
    assert!(setup.pid("mxv-redis").is_some());
}

#[test]
fn a_declared_task_without_needs_starts_nothing_and_prints_nothing() {
    let setup = Setup::new(&format!("{STORE}{}", check("echo done", "")));

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "done\n");
    assert_eq!(stderr(&output), "");
    assert_eq!(setup.pid("mxv-services"), None);
}

#[test]
fn a_second_run_starts_nothing_prints_nothing_and_keeps_the_services_pid() {
    let setup = Setup::new(&format!("{STORE}{}", check(ASK_STORE, "\"store\"")));
    setup.run();
    let before = setup.pid("mxv-services");
    assert!(before.is_some());

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert_eq!(stderr(&output), "");
    assert_eq!(setup.pid("mxv-services"), before);
}

#[test]
fn a_second_run_asks_a_server_its_version_no_more_often_than_exec() {
    let setup = Setup::new(&format!("{CACHE}{}", check("true", "\"cache\"")));
    setup.fake_redis(SERVES);
    let first = setup.run();
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let asked = |run: &dyn Fn()| {
        let before = setup.count("versions");
        run();
        setup.count("versions") - before
    };

    let exec = asked(&|| assert_eq!(setup.exec_true(), ""));
    let run = asked(&|| assert_eq!(stderr(&setup.run()), ""));

    assert_eq!(exec, 1);
    assert!(run <= exec, "run asked {run} times and exec {exec} times");
    assert_eq!(setup.count("served"), 1);
}

#[test]
fn two_runs_at_once_both_pass_and_one_starts_the_services() {
    let setup = Setup::new(&format!("{CACHE}{}", check("echo ran", "\"cache\"")));
    // The start outlasts the 5 seconds after which a command that waits for
    // the workspace's lock used to fail.
    setup.fake_redis(&format!("sleep 7; {SERVES}"));
    let run = || {
        setup
            .mxv(&["run", "-w", NAME, "check"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = run();
    wait_for("the fake server never started", || {
        setup.count("served") == 1
    });

    let second = run().wait_with_output().unwrap();
    let first = first.wait_with_output().unwrap();

    assert_eq!(first.status.code(), Some(0), "{first:?}");
    assert_eq!(stderr(&first), STARTS_CACHE);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(stdout(&second), "ran\n");
    assert_eq!(
        stderr(&second),
        "mxv: waiting for another mxv command of the workspace triage to finish.\n"
    );
    assert_eq!(setup.count("served"), 1);
}

#[test]
fn ctrl_c_while_services_start_stops_them_and_runs_no_task() {
    let setup = Setup::new(&format!("{CACHE}{}", check("touch ran", "\"cache\"")));
    setup.fake_redis("exec sleep 600");
    let child = setup
        .mxv(&["run", "-w", NAME, "check"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("the fake server never started", || {
        setup.count("served") == 1
    });

    let output = interrupt(child);

    assert_eq!(output.status.code(), Some(130), "{output:?}");
    assert_eq!(stderr(&output), STARTS_CACHE);
    assert_eq!(setup.pid("mxv-redis"), None);
    assert!(!setup.checkout("app").join("ran").exists());
}

#[test]
fn ctrl_c_after_the_services_start_runs_no_task_and_leaves_them_running() {
    let task = check("touch ran", "\"store\"").replace("gate = false\n", "");
    let setup = Setup::new(&format!("{STORE}{task}"));
    // A daemon that takes the request for a place and answers nothing holds
    // mxv between the start of the services and the task.
    let socket = setup.root().join("d.sock");
    let daemon = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let child = setup
        .mxv(&["run", "-w", NAME, "check"])
        .env("DEADBAND_SOCKET", &socket)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _asked = daemon.accept().unwrap();

    let output = interrupt(child);

    assert!(!output.status.success(), "{output:?}");
    assert!(!setup.checkout("app").join("ran").exists());
    assert!(setup.pid("mxv-services").is_some());
}

#[test]
fn a_service_that_fails_to_start_runs_no_task_and_names_its_log() {
    let setup = Setup::new(&format!("{CACHE}{}", check("touch ran", "\"cache\"")));
    setup.fake_redis("echo 'fake server stops'; exit 3");

    let output = setup.run();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stdout(&output), "");
    let shown = stderr(&output);
    assert!(
        shown.starts_with(&format!(
            "{STARTS_CACHE}mxv: the task \"check\" did not run, because its services did not start.\n"
        )),
        "{shown}"
    );
    assert!(shown.contains("mxv::process::exited"), "{shown}");
    assert!(
        shown.contains("mxv logs --workspace triage mxv-redis"),
        "{shown}"
    );
    assert!(!shown.contains("fake server stops"), "{shown}");
    assert!(!setup.checkout("app").join("ran").exists());
    assert_eq!(setup.pid("mxv-redis"), None);
}

#[test]
fn the_task_keeps_its_output_and_exit_code_and_a_pipe_on_stdout_closes_when_it_ends() {
    let setup = Setup::new(&format!(
        "{STORE}{}",
        check("echo out; echo err >&2; exit 7", "\"store\"")
    ));
    let mut child = setup
        .mxv(&["run", "-w", NAME, "check"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let begun = Instant::now();

    // The read ends once every process that holds the pipe has closed it.
    let mut shown = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut shown)
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert!(begun.elapsed() < MOST_WAIT);
    assert_eq!(shown, "out\n");
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(stderr(&output), format!("{STARTS_STORE}err\n"));
    assert!(setup.pid("mxv-services").is_some());
}

#[test]
fn the_end_of_a_task_without_a_terminal_stops_no_service_and_names_none() {
    let setup = Setup::new(&format!(
        "{STORE}{}",
        check("sleep 600 & echo $! > pid", "\"store\"")
    ));
    // In a session of its own, mxv has no controlling terminal, so it ends
    // what the task leaves running.
    let output = setup
        .prepared("/usr/bin/perl")
        .args([
            "-MPOSIX",
            "-e",
            "POSIX::setsid() or die qq(setsid: $!); exec { $ARGV[0] } @ARGV or die qq(exec: $!)",
            env!("CARGO_BIN_EXE_mxv"),
            "run",
            "-w",
            NAME,
            "check",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        stderr(&output),
        format!(
            "{STARTS_STORE}mxv stopped processes that the task left running. A process that must keep running belongs in mxv.toml.\n"
        )
    );
    assert!(setup.pid("mxv-services").is_some());
}

#[test]
fn a_run_starts_services_with_no_grant_and_leaves_a_running_process_running() {
    let worker = "[processes.worker]\nargv = [\"sleep\", \"600\"]\npermissions = {}\n";
    let setup = Setup::new(&format!("{STORE}{worker}{}", check(ASK_STORE, "\"store\"")));

    let ungranted = setup.run();

    assert_eq!(ungranted.status.code(), Some(0), "{ungranted:?}");
    assert_eq!(stderr(&ungranted), STARTS_STORE);
    assert_eq!(setup.pid("worker"), None);
    setup.json(&["down", "-w", NAME]);
    setup.json(&["up", "-w", NAME, "worker"]);
    let worker = setup.pid("worker");
    assert!(worker.is_some());
    assert_eq!(setup.pid("mxv-services"), None);

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(setup.pid("mxv-services").is_some());
    assert_eq!(setup.pid("worker"), worker);
}

#[test]
fn a_task_of_one_checkout_starts_a_service_of_another() {
    let setup = Setup::of(&["--repo", "app", "--repo", "app", "--as", "second"]);
    setup.fake_redis(SERVES);
    setup.write_manifest("app", &format!("{STORE}{}", check(ASK_STORE, "\"store\"")));
    setup.write_manifest("second", CACHE);

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert!(setup.pid("mxv-services").is_some());
    assert!(setup.pid("mxv-redis").is_some());
}

#[test]
fn exec_names_a_stopped_backend_once_starts_nothing_and_is_silent_when_it_runs() {
    let setup = Setup::new(STORE);
    let line = "mxv: mxv-services is not running, and `mxv exec` starts no services; `mxv up --workspace triage mxv-services` starts it.\n";

    assert_eq!(setup.exec_true(), line);
    assert_eq!(setup.pid("mxv-services"), None);

    // The command that the line names works as printed.
    let output = setup
        .mxv(&["up", "--workspace", NAME, "mxv-services"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(setup.exec_true(), "");
}

#[test]
fn exec_names_every_stopped_backend_in_one_line_with_one_command() {
    let setup = Setup::new(&format!("{STORE}{CACHE}"));
    setup.fake_redis(SERVES);

    let shown = setup.exec_true();

    assert_eq!(shown.lines().count(), 1, "{shown}");
    assert!(
        shown.contains(
            " are not running, and `mxv exec` starts no services; `mxv up --workspace triage mxv-"
        ) && shown.contains("mxv-services")
            && shown.contains("mxv-redis")
            && shown.ends_with("` starts them.\n")
            && !shown.contains("mxv-provision"),
        "{shown}"
    );
}

#[test]
fn a_run_restarts_a_service_whose_settings_changed_and_says_so() {
    let task = check("true", "\"cache\"");
    let setup = Setup::new(&format!("{CACHE}{task}"));
    setup.fake_redis(SERVES);
    setup.run();
    let before = setup.pid("mxv-redis");
    let more = "[service.sessions]\nkind = \"redis\"\n";
    setup.write_manifest("app", &format!("{CACHE}{more}{task}"));

    // The server still runs, so exec has no stopped service to name.
    assert_eq!(setup.exec_true(), "");
    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        stderr(&output),
        "mxv: restarting mxv-redis, whose settings changed, and starting mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n"
    );
    assert!(setup.pid("mxv-redis").is_some());
    assert_ne!(setup.pid("mxv-redis"), before);
}

/// Runs `mxv run -w <NAME> --no-services check`.
fn run_without_services(setup: &Setup) -> Output {
    setup
        .mxv(&["run", "-w", NAME, "--no-services", "check"])
        .output()
        .unwrap()
}

#[test]
fn no_services_starts_nothing_names_the_stopped_service_and_keeps_the_tasks_output_and_code() {
    let setup = Setup::new(&format!(
        "{STORE}{}",
        check("echo $STORE_TABLE; exit 7", "\"store\"")
    ));

    let output = run_without_services(&setup);

    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(stdout(&output), "mxv-test-items\n");
    assert_eq!(
        stderr(&output),
        "mxv: mxv-services is not running, and `mxv run --no-services` starts no services; `mxv up --workspace triage mxv-services` starts it.\n"
    );
    assert_eq!(setup.pid("mxv-services"), None);
}

#[test]
fn no_services_prints_nothing_when_the_services_run() {
    let setup = Setup::new(&format!("{STORE}{}", check(ASK_STORE, "\"store\"")));
    setup.run();
    let before = setup.pid("mxv-services");

    let output = run_without_services(&setup);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert_eq!(stderr(&output), "");
    assert_eq!(setup.pid("mxv-services"), before);
}

#[test]
fn no_services_names_only_a_service_that_the_task_receives() {
    let setup = Setup::new(&format!("{STORE}{CACHE}{}", check("true", "\"cache\"")));
    setup.fake_redis(SERVES);

    let shown = stderr(&run_without_services(&setup));

    assert!(
        shown.starts_with("mxv: mxv-redis is not running"),
        "{shown}"
    );
    assert!(!shown.contains("mxv-services"), "{shown}");
    assert_eq!(setup.count("served"), 0);
}

#[test]
fn no_services_restarts_no_service_whose_settings_changed() {
    let task = check("true", "\"cache\"");
    let setup = Setup::new(&format!("{CACHE}{task}"));
    setup.fake_redis(SERVES);
    setup.run();
    let before = setup.pid("mxv-redis");
    let more = "[service.sessions]\nkind = \"redis\"\n";
    setup.write_manifest("app", &format!("{CACHE}{more}{task}"));

    let output = run_without_services(&setup);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stderr(&output), "");
    assert_eq!(setup.pid("mxv-redis"), before);
}

#[test]
fn a_run_after_a_kill_during_the_start_waits_until_the_server_is_ready_and_restarts_nothing() {
    let setup = Setup::new("");
    let root = setup.root().display().to_string();
    setup.write_manifest(
        "app",
        &format!(
            "{CACHE}{}",
            check(&format!("test -e '{root}/ready'"), "\"cache\"")
        ),
    );
    // The log of the server keeps the ready line of an earlier start, which
    // must not count for the next one.
    setup.fake_redis(&format!("touch '{root}/ready'; {SERVES}"));
    let earlier = setup.run();
    assert_eq!(earlier.status.code(), Some(0), "{earlier:?}");
    setup.json(&["down", "-w", NAME]);
    fs::remove_file(setup.root().join("ready")).unwrap();
    setup.fake_redis(&format!("sleep 4; touch '{root}/ready'; {SERVES}"));
    let mut killed = setup
        .mxv(&["run", "-w", NAME, "check"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("the fake server never started", || {
        setup.count("served") == 2
    });
    killed.kill().unwrap();
    killed.wait().unwrap();

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        stderr(&output),
        "mxv: waiting for mxv-redis, which is still starting, and starting mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n"
    );
    assert_eq!(setup.count("served"), 2);
    // The record holds the readiness now, so the next run waits for nothing.
    assert_eq!(stderr(&setup.run()), "");
}

/// The fault that a run names when it starts a PostgreSQL whose pgvector is
/// older than 0.8.7.
const PGVECTOR_FAULT: &str = "CVE-2026-103484";

/// Returns a setup whose task `check` needs a postgres service with pgvector
/// 0.8.6, from a fake PostgreSQL.
fn old_pgvector() -> Setup {
    let setup = Setup::new(&format!(
        "{}{}",
        fake_postgres::VECTOR_DB,
        check("true", "\"db\"")
    ));
    let root = setup.root();
    fake_postgres::install(&root.join("bin"), &root.join("share"), "0.8.6");
    setup
}

#[test]
fn a_run_warns_once_of_an_old_pgvector_when_it_starts_the_server_and_not_when_it_runs() {
    let setup = old_pgvector();
    // A command that starts no service says nothing about it.
    assert!(!setup.exec_true().contains(PGVECTOR_FAULT));
    assert!(!stderr(&run_without_services(&setup)).contains(PGVECTOR_FAULT));

    let first = setup.run();

    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let shown = stderr(&first);
    assert_eq!(shown.matches(PGVECTOR_FAULT).count(), 1, "{shown}");
    assert!(shown.contains("\nwarning: pgvector "), "{shown}");
    assert_eq!(stdout(&first), "");

    let second = setup.run();
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(stderr(&second), "");
}

#[test]
fn a_run_that_starts_another_service_beside_a_running_server_says_nothing_of_an_old_pgvector() {
    let setup = old_pgvector();
    setup.run();
    let before = setup.pid("mxv-postgres");
    setup.fake_redis("exit 3");
    let task = check("true", "\"db\", \"cache\"");
    setup.write_manifest("app", &format!("{}{CACHE}{task}", fake_postgres::VECTOR_DB));

    // The start of Redis fails, and then it works.
    let failed = setup.run();
    setup.fake_redis(SERVES);
    let worked = setup.run();

    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert_eq!(worked.status.code(), Some(0), "{worked:?}");
    for output in [failed, worked] {
        let shown = stderr(&output);
        assert!(shown.contains("starting mxv-redis"), "{shown}");
        assert!(!shown.contains(PGVECTOR_FAULT), "{shown}");
    }
    assert_eq!(setup.pid("mxv-postgres"), before);
}

#[test]
fn a_run_whose_server_does_not_start_warns_once_of_an_old_pgvector() {
    let setup = old_pgvector();
    setup.fake("psql", "exit 1");

    let output = setup.run();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let shown = stderr(&output);
    assert_eq!(shown.matches(PGVECTOR_FAULT).count(), 1, "{shown}");
}

#[test]
fn yes_stops_the_services_that_a_run_left_running_and_archives() {
    let setup = Setup::new(&format!("{STORE}{}", check("true", "\"store\"")));
    let output = setup.run();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let pid = setup.pid("mxv-services").unwrap();

    let document = setup.json(&["archive", "-w", NAME, "--yes"]);

    assert!(
        document["data"]["stopped"]
            .to_string()
            .contains("mxv-services"),
        "{document}"
    );
    assert!(!setup.checkout("app").exists(), "{document}");
    let alive = Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .unwrap();
    assert!(!alive.status.success(), "the service {pid} still runs");
}
