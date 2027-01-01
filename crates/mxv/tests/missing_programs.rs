//! End-to-end tests of a workspace that declares a service whose program
//! this machine lacks, or has too old: which commands of `mxv run`,
//! `mxv exec` and `mxv up` still work, which refuse, and what they print.
//!
//! Each workspace has a dynamodb service, which mxv serves itself, and a
//! redis service. A test puts a fake `redis-server`, a shell script, on
//! `PATH` or leaves it out, so no test needs a program on the host or meets
//! one that the host has. `up` with no name refuses as before, which
//! `up_refuses_an_s3_service_when_no_rustack_is_on_path_and_starts_nothing`
//! in `services.rs` covers.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the files that a person would and start mxv"
)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// The workspace of each test.
const NAME: &str = "triage";

/// The programs that serve a redis service.
const REDIS: [&str; 2] = ["redis-server", "valkey-server"];

/// A dynamodb service with one table, and a redis service.
const SERVICES: &str = "[service.store]\nkind = \"dynamodb\"\ntables.mxv-test-items = { hash = \"pk:S\" }\nenv = { STORE_TABLE = \"{table.mxv-test-items}\" }\n[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";

/// The line that says the redis service is left out, because no program of
/// it is on `PATH`.
const LEFT_OUT: &str = "warning: mxv-redis is left out, because this machine cannot start it: mxv runs `redis-server` or `valkey-server` from PATH, and no directory of PATH holds it; install Redis or Valkey 7.2 or later with `brew install redis` or `brew install valkey`, or with any tool that puts `redis-server` or `valkey-server` on PATH.\n";

/// The line of a run that starts what this machine can start for `check`.
const STARTS_STORE: &str = "mxv: starting mxv-aws and mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n";

/// The script of a task that asks DynamoDB for its table and fails when it
/// is not there.
const ASK_STORE: &str = r#"curl -sSf -o /dev/null -X POST "$AWS_ENDPOINT_URL_DYNAMODB" -H 'X-Amz-Date: 20260101T000000Z' -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0' -H 'X-Amz-Target: DynamoDB_20120810.DescribeTable' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"TableName\":\"$STORE_TABLE\"}" && echo reached"#;

/// The script that prints what a command receives of the redis service.
const SHOW_CACHE: &str = "echo \"$CACHE_URL $MXV_PORT_MXV_REDIS\"";

/// Returns [`SERVICES`] and the task `check`, which runs `script` and needs
/// `needs`. It asks deadband nothing, so mxv writes no line about the
/// missing daemon.
fn manifest(script: &str, needs: &str) -> String {
    format!(
        "{SERVICES}[tasks.check]\nargv = [\"sh\", \"-c\", {}]\ngate = false\nneeds = [{needs}]\n",
        serde_json::to_string(script).unwrap()
    )
}

/// Returns what `output` wrote to standard error.
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Returns what `output` wrote to standard output.
fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories, a directory of fake programs that is first on `PATH`, and
/// one workspace, which it stops when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The `PATH` of each run of mxv.
    path: String,
    /// The block of host ports that the state directory allocates from, which
    /// the test holds until it ends.
    _ports: PortBlock,
}

impl Setup {
    /// Creates the workspace [`NAME`] with `manifest` as its checkout's
    /// `mxv.toml`, on a machine without a program for its redis service.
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
        let root = dir.path().canonicalize().unwrap();
        repository(&root);
        fs::create_dir_all(root.join("config/mxv")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fake_rustack::install(&root.join("bin"));
        let ports = PortBlock::claim();
        fs::write(root.join("config/mxv/config.toml"), ports.config_line()).unwrap();
        let setup = Self {
            path: path_without_redis(&root),
            dir,
            _ports: ports,
        };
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

    /// Installs a fake `redis-server` of `version`.
    fn install_redis(&self, version: &str) {
        self.fake(
            "redis-server",
            &format!(
                "if [ \"$*\" = --version ]; then \
                 echo 'Redis server v={version} sha=00000000:0 malloc=libc bits=64'; exit 0; fi\n\
                 echo 'Ready to accept connections'; exec sleep 600"
            ),
        );
    }

    fn uninstall_redis(&self) {
        fs::remove_file(self.root().join("bin/redis-server")).unwrap();
    }

    /// Puts a fake `mise` on `PATH` whose one task, `check`, prints its
    /// arguments and exits with 7.
    fn fake_mise(&self) {
        self.fake(
            "mise",
            "if [ \"$1\" = tasks ]; then echo '[{\"name\":\"check\"}]'; else shift 2; echo \"ran $*\"; exit 7; fi",
        );
    }

    /// Runs `mxv <args>`.
    fn mxv(&self, args: &[&str]) -> Output {
        self.start(env!("CARGO_BIN_EXE_mxv"), args)
    }

    /// Runs `program` with `args` and the directory and variables of each
    /// run of mxv.
    fn start(&self, program: &str, args: &[&str]) -> Output {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(program)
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
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Runs `line`, a command line that mxv printed, in a shell, as a person
    /// who pastes it does.
    fn paste(&self, line: &str) -> Output {
        let bin = self.root().join("bin/mxv");
        if !bin.exists() {
            symlink(env!("CARGO_BIN_EXE_mxv"), bin).unwrap();
        }
        self.start("/bin/sh", &["-c", line])
    }

    /// Runs `mxv run -w <NAME> check`.
    fn run(&self) -> Output {
        self.mxv(&["run", "-w", NAME, "check"])
    }

    /// Runs `script` in a shell through `mxv exec`.
    fn exec(&self, script: &str) -> Output {
        self.mxv(&[
            "exec",
            "-w",
            NAME,
            "--no-gate",
            "--",
            "/bin/sh",
            "-c",
            script,
        ])
    }

    /// Runs `mxv <args> --json`, asserts that it succeeded, and returns the
    /// document.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.mxv(&[args, &["--json"]].concat());
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Returns the process id of the running unit `name`, or `None` when it
    /// does not run.
    fn pid(&self, name: &str) -> Option<u64> {
        // `status` exits with 1 when a unit has failed.
        let output = self.mxv(&["status", "-w", NAME, "--json"]);
        let status: Value = serde_json::from_slice(&output.stdout).unwrap();
        let row = status["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)?;
        row["pid"].as_u64().filter(|_| row["state"] == "running")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.mxv(&["down", "-w", NAME]);
    }
}

/// Returns the `PATH` of a machine without Redis and Valkey: the directory
/// of fake programs in `root`, and then each directory of [`PATH`]. One that
/// holds either program is replaced by a directory of links to the others.
fn path_without_redis(root: &Path) -> String {
    let mut dirs = vec![root.join("bin")];
    for (index, dir) in PATH.split(':').map(PathBuf::from).enumerate() {
        if !REDIS.iter().any(|program| dir.join(program).exists()) {
            dirs.push(dir);
            continue;
        }
        let links = root.join(format!("path-{index}"));
        fs::create_dir(&links).unwrap();
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            if !REDIS.iter().any(|program| entry.file_name() == *program) {
                symlink(entry.path(), links.join(entry.file_name())).unwrap();
            }
        }
        dirs.push(links);
    }
    let dirs: Vec<String> = dirs.iter().map(|dir| dir.display().to_string()).collect();
    dirs.join(":")
}

/// Returns the first command line of `text` that starts with `start`, up to
/// the backtick or the end of the line that follows it.
fn printed_command(text: &str, start: &str) -> String {
    let at = text
        .find(start)
        .unwrap_or_else(|| panic!("no {start:?} in {text}"));
    text[at..]
        .split(['`', '\n'])
        .next()
        .unwrap()
        .trim_end()
        .to_owned()
}

#[test]
fn a_task_runs_with_its_service_when_the_program_of_another_service_is_missing() {
    let setup = Setup::new(&manifest(ASK_STORE, "\"store\""));

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert_eq!(stderr(&output), format!("{STARTS_STORE}{LEFT_OUT}"));
    let served = setup.pid("mxv-aws");
    assert!(served.is_some());

    let second = setup.run();

    assert_eq!(second.status.code(), Some(0), "{second:?}");
    assert_eq!(stdout(&second), "reached\n");
    assert_eq!(stderr(&second), "");
    assert_eq!(setup.pid("mxv-aws"), served);
}

#[test]
fn a_task_without_needs_runs_and_prints_nothing_when_a_program_is_missing() {
    let setup = Setup::new(&manifest("echo done", ""));

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "done\n");
    assert_eq!(stderr(&output), "");
    assert_eq!(setup.pid("mxv-aws"), None);
}

#[test]
fn a_task_that_needs_the_missing_program_is_refused_and_does_not_run() {
    let setup = Setup::new(&manifest("touch ran", "\"store\", \"cache\""));

    let output = setup.run();

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let shown = stderr(&output);
    assert!(shown.contains("mxv::service::binary_missing"), "{shown}");
    assert!(!shown.contains("--no-services"), "{shown}");
    assert!(!shown.contains("is left out"), "{shown}");
    assert!(!setup.checkout("app").join("ran").exists());
    assert_eq!(setup.pid("mxv-aws"), None);
}

#[test]
fn a_mise_task_is_refused_with_a_step_that_runs_it_without_services() {
    let setup = Setup::new(SERVICES);
    setup.fake_mise();

    let refused = setup.mxv(&["run", "-w", NAME, "check", "--", "--fast", "two words"]);

    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let shown = stderr(&refused);
    assert!(shown.contains("mxv::service::binary_missing"), "{shown}");
    let step = printed_command(&shown, "mxv run ");
    assert!(
        step.starts_with("mxv run --workspace triage --no-services check"),
        "{step}"
    );

    let output = setup.paste(&step);

    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(
        stdout(&output).starts_with("ran ") && stdout(&output).ends_with("--fast two words\n"),
        "{output:?}"
    );
    assert!(stderr(&output).contains(LEFT_OUT), "{output:?}");
}

#[test]
fn the_step_of_a_mise_task_that_two_checkouts_have_names_the_checkout_that_was_given() {
    let setup = Setup::of(&["--repo", "app", "--repo", "app", "--as", "second"]);
    setup.write_manifest("app", SERVICES);
    setup.fake_mise();

    let refused = setup.mxv(&["run", "-w", NAME, "--repo", "second", "check"]);

    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let output = setup.paste(&printed_command(&stderr(&refused), "mxv run "));
    assert_eq!(output.status.code(), Some(7), "{output:?}");
}

#[test]
fn a_mise_task_with_a_word_that_no_command_line_prints_gets_no_step_that_runs_it() {
    let setup = Setup::new(SERVICES);
    setup.fake_mise();

    let refused = setup.mxv(&["run", "-w", NAME, "check", "\u{1b}[2J"]);

    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let shown = stderr(&refused);
    assert!(shown.contains("mxv::service::binary_missing"), "{shown}");
    assert!(!shown.contains("--no-services"), "{shown}");
}

#[test]
fn exec_runs_the_command_and_warns_once_for_each_service_that_cannot_start() {
    let setup = Setup::new(SERVICES);

    let output = setup.exec(&format!("{SHOW_CACHE}; exit 7"));

    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(
        stderr(&output),
        format!(
            "{LEFT_OUT}mxv: mxv-aws is not running, and `mxv exec` starts no services; `mxv up --workspace triage mxv-aws` starts it.\n"
        )
    );
    let received = stdout(&output);
    let (url, port) = received.trim_end().split_once(' ').unwrap();
    assert!(port.parse::<u16>().is_ok(), "{received}");
    assert_eq!(url, format!("redis://127.0.0.1:{port}/0"));
    // The command receives the same with the program installed.
    setup.install_redis("7.2.4");
    assert_eq!(stdout(&setup.exec(SHOW_CACHE)), received);
}

#[test]
fn a_run_starts_the_service_that_was_left_out_once_its_program_is_installed() {
    let setup = Setup::new(&manifest(SHOW_CACHE, "\"store\""));
    let before = setup.run();
    assert_eq!(before.status.code(), Some(0), "{before:?}");
    assert!(stderr(&before).ends_with(LEFT_OUT), "{before:?}");
    let served = setup.pid("mxv-aws");
    assert_eq!(setup.pid("mxv-redis"), None);
    setup.install_redis("7.2.4");

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        stderr(&output),
        "mxv: starting mxv-redis and mxv-provision for the task \"check\"; the services run until `mxv down --workspace triage`.\n"
    );
    assert_eq!(stdout(&output), stdout(&before));
    assert!(setup.pid("mxv-redis").is_some());
    assert_eq!(setup.pid("mxv-aws"), served);
    assert_eq!(stderr(&setup.run()), "");
}

#[test]
fn a_running_service_whose_program_is_gone_keeps_running_without_a_warning_and_down_stops_it() {
    let setup = Setup::new(&manifest(ASK_STORE, "\"store\""));
    setup.install_redis("7.2.4");
    let first = setup.run();
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let redis = setup.pid("mxv-redis");
    assert!(redis.is_some());
    setup.uninstall_redis();

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    assert!(!stderr(&output).contains("mxv-redis"), "{output:?}");
    assert_eq!(setup.pid("mxv-redis"), redis);
    assert_eq!(stderr(&setup.exec("true")), "");
    let down = setup.mxv(&["down", "-w", NAME]);
    assert_eq!(down.status.code(), Some(0), "{down:?}");
    assert_eq!(setup.pid("mxv-redis"), None);
}

#[test]
fn up_of_one_service_starts_it_when_the_program_of_another_is_missing() {
    let setup = Setup::new(SERVICES);
    let up = printed_command(&stderr(&setup.exec("true")), "mxv up ");

    let output = setup.paste(&up);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stderr(&output), LEFT_OUT);
    assert!(!stdout(&output).contains("mxv-redis"), "{output:?}");
    assert!(setup.pid("mxv-aws").is_some());
    // The provisioning creates the resources of every service, so its name
    // needs them all, and so does the name of the missing one.
    for name in ["mxv-provision", "mxv-redis", "cache"] {
        let refused = setup.mxv(&["up", "-w", NAME, name]);
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        assert!(
            stderr(&refused).contains("mxv::service::binary_missing"),
            "{refused:?}"
        );
    }
}

#[test]
fn a_program_that_is_too_old_is_left_out_like_a_missing_one() {
    let setup = Setup::new(&manifest(ASK_STORE, "\"store\""));
    setup.install_redis("6.0.1");

    let output = setup.run();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "reached\n");
    let shown = stderr(&output);
    assert!(
        shown.contains("warning: mxv-redis is left out, because this machine cannot start it: ")
            && shown.contains("is version \"6.0.1\", and mxv needs"),
        "{shown}"
    );
    assert_eq!(setup.pid("mxv-redis"), None);
}

#[test]
fn no_services_warns_only_for_a_service_that_the_task_receives() {
    let without = |needs: &str| {
        let setup = Setup::new(&manifest("echo done; exit 7", needs));
        let output = setup.mxv(&["run", "-w", NAME, "--no-services", "check"]);
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert_eq!(stdout(&output), "done\n");
        assert_eq!(setup.pid("mxv-aws"), None);
        stderr(&output)
    };

    assert_eq!(without("\"cache\""), LEFT_OUT);
    assert!(!without("\"store\"").contains("mxv-redis"));
    assert_eq!(without(""), "");
}
