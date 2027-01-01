//! End-to-end tests of the order in which `mxv up` and `mxv restart` name
//! missing approvals, read secrets, build, stop and start.
//!
//! No test reads a real store. A fake `op`, first on `PATH`, answers each read
//! with a made-up value or fails, and it and each build append a line to one
//! file, `events`, which shows what came first. Every run sets
//! `MXV_TEST_KEYCHAIN`, so none reads the login Keychain. The tests that end
//! mxv with a signal send it to a process that they started.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the files that a person would, start mxv, signal it and wait for it"
)]
#![expect(
    clippy::disallowed_types,
    reason = "the tests hold the mxv that they signal, and wait for it"
)]

#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "one test runs mxv at a terminal and reads no document"
)]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use multiverse::{Runs, Store, WorkspaceName};
use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::terminal::script_args;
use crate::test_ports::PortBlock;

/// The workspace of each test.
const NAME: &str = "cart";

/// The start of every value that the fake `op` gives.
const VALUE: &str = "made-up-value";

/// The body of an `op` that gives each reference a value: `op read` one, and
/// `op inject` one for each placeholder of its standard input.
const WORKS: &str = "case \"$1\" in\n  inject) sed -e 's#{{ op://\\([^ ]*\\) }}#made-up-value-\\1#g' ;;\n  *) printf 'made-up-value' ;;\nesac";

/// The body of an `op` whose prompt the person dismissed.
const DISMISSED: &str = "echo '[ERROR] 2026/12/24 07:00:00 authorization prompt dismissed, please try again' >&2\nexit 1";

/// Returns the unit `name`, which builds, prints `ready` and then runs, with
/// the keys `more`.
fn unit(name: &str, more: &str) -> String {
    format!(
        "[processes.{name}]\nargv = [\"sh\", \"-c\", \"env > {name}.env; echo ready; exec sleep 60\"]\nready = {{ log = \"^ready$\" }}\nbuild = [\"sh\", \"-c\", \"echo build {name} >> $EVENTS; env > {name}.build\"]\n{more}\n"
    )
}

/// Returns the unit `name` of [`unit`], which reads the secrets of the file
/// `<name>.toml` and depends on `needs`.
fn reader(name: &str, needs: &str) -> String {
    unit(
        name,
        &format!("starmap = \"{name}.toml\"\ndepends_on = [{needs}]"),
    )
}

/// Returns a starmap file with a 1Password secret for each of `variables`,
/// which `unset` says is required or optional.
fn spec(variables: &[(&str, &str)]) -> String {
    let one = |(variable, unset): &(&str, &str)| {
        format!(
            "[variables.{variable}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"op://acme-staging/shop/{variable}\" }}\n\n"
        )
    };
    variables.iter().map(one).collect()
}

/// What a run of mxv gave.
struct Ran {
    /// The exit code.
    code: i32,
    /// The JSON document.
    document: Value,
    /// Standard error.
    stderr: String,
}

impl Ran {
    /// Returns the states of the units that the document lists, by name.
    fn states(&self) -> Vec<(String, String)> {
        let rows = self.document["data"].as_array().unwrap();
        let text = |row: &Value, key: &str| row[key].as_str().unwrap().to_owned();
        rows.iter()
            .map(|row| (text(row, "name"), text(row, "state")))
            .collect()
    }

    /// Returns the code and the key of each failure.
    fn failures(&self) -> Vec<(String, String)> {
        let failures = self.document["failures"].as_array().unwrap();
        let text = |row: &Value, key: &str| row[key].as_str().unwrap().to_owned();
        failures
            .iter()
            .map(|failure| (text(failure, "code"), text(failure, "key")))
            .collect()
    }

    /// Returns the last line of standard error.
    fn last_line(&self) -> &str {
        self.stderr.lines().last().unwrap_or_default()
    }
}

/// A temporary directory with a repository, a workspace root, the XDG
/// directories, a directory of fake programs that is first on `PATH`, and the
/// workspace [`NAME`], which it stops when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of host ports, which the test holds until it ends.
    _ports: PortBlock,
}

impl Setup {
    /// Creates the workspace with `manifest` as its checkout's `mxv.toml`, a
    /// starmap file `<unit>.toml` for each of `specs`, and an `op` that works.
    /// `$EVENTS` in the manifest is the path of the events' file.
    fn new(manifest: &str, specs: &[(&str, String)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        repository(&root);
        fs::create_dir_all(root.join("config/mxv")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fake_rustack::install(&root.join("bin"));
        let ports = PortBlock::claim();
        fs::write(root.join("config/mxv/config.toml"), ports.config_line()).unwrap();
        let setup = Self { dir, _ports: ports };
        setup.op(WORKS);
        let made = setup.command(&["new", NAME, "--repo", "app"]).output();
        assert!(made.as_ref().unwrap().status.success(), "{made:?}");
        let events = setup.root().join("events");
        let manifest = manifest.replace("$EVENTS", &events.display().to_string());
        fs::write(setup.checkout().join("mxv.toml"), manifest).unwrap();
        for (name, spec) in specs {
            fs::write(setup.checkout().join(format!("{name}.toml")), spec).unwrap();
        }
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self) -> PathBuf {
        self.root().join("workspaces").join(NAME).join("app")
    }

    /// Puts an `op` first on `PATH` that adds a line to the events and then
    /// runs the shell text `body`.
    fn op(&self, body: &str) {
        let path = self.root().join("bin/op");
        let events = self.root().join("events");
        let script = format!("#!/bin/sh\necho op >> '{}'\n{body}\n", events.display());
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Returns `program` with only the variables of a run.
    fn program(&self, program: &str) -> Command {
        let root = self.root();
        for dir in PATH.split(':') {
            assert!(
                !Path::new(dir).join("op").exists(),
                "{dir} holds an op, so a test could run the real one"
            );
        }
        let mut command = Command::new(program);
        command
            .current_dir(&root)
            .env_clear()
            .env("PATH", format!("{}:{PATH}", root.join("bin").display()))
            .env("HOME", root.join("home"))
            .env("MXV_ROOT", root.join("workspaces"))
            .envs(GIT_ENV.iter().copied());
        for name in ["CONFIG", "STATE", "DATA", "CACHE"] {
            command.env(format!("XDG_{name}_HOME"), root.join(name.to_lowercase()));
        }
        command
    }

    /// Returns `mxv` with `args`, without a terminal.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.program(env!("CARGO_BIN_EXE_mxv"));
        command.args(args).stdin(Stdio::null());
        command
    }

    /// Runs `mxv` with `args` and `--json`, once every permission is granted.
    fn mxv(&self, args: &[&str]) -> Ran {
        grants::before(&self.root().join("state/mxv"), args);
        self.ungranted(args)
    }

    /// Runs `mxv` with `args` and `--json`.
    fn ungranted(&self, args: &[&str]) -> Ran {
        let output = self.command(args).arg("--json").output().unwrap();
        ran(&output)
    }

    /// Approves each secret that the units `names`, or every unit, read.
    fn approve(&self, names: &[&str]) {
        let state = self.root().join("state/mxv");
        let store = Store::new(state.join("workspaces"));
        let runs = Runs::new(&state);
        let name: WorkspaceName = NAME.parse().unwrap();
        let id = {
            let lock = runs.lock(&name).unwrap();
            runs.stable_id(&lock, &store, &name).unwrap()
        };
        let workspace = store.read(&name).unwrap().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap();
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let ask = runs
            .secret_granting(&id, &workspace, &manifest, &names)
            .unwrap()
            .asks
            .pop()
            .expect("the units read a secret that no person approved");
        runs.grant_secrets(&ask).unwrap();
    }

    /// Returns the lines of the events so far.
    fn events(&self) -> Vec<String> {
        let text = fs::read_to_string(self.root().join("events")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// Forgets the events so far.
    fn forget_events(&self) {
        let _ = fs::remove_file(self.root().join("events"));
    }

    /// Returns the process id of the running unit `name`.
    fn pid(&self, name: &str) -> u64 {
        let status = self.ungranted(&["status", "-w", NAME]);
        let rows = status.document["data"].as_array().unwrap();
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        row["pid"]
            .as_u64()
            .unwrap_or_else(|| panic!("{name} does not run: {row}"))
    }

    /// Returns the files under the state and data directories that hold a
    /// value of the fake `op`.
    fn files_with_a_value(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for dir in ["state", "data"] {
            holding(&self.root().join(dir), &mut found);
        }
        found
    }

    /// Starts `mxv` with `args` and waits until the fake `op` has run `runs`
    /// times.
    fn asking(&self, args: &[&str], runs: usize) -> Child {
        grants::before(&self.root().join("state/mxv"), args);
        let child = self
            .command(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        until("op runs", || {
            self.events().iter().filter(|event| *event == "op").count() >= runs
        });
        child
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.command(&["down", "-w", NAME]).output();
    }
}

/// Returns what `output`, of a run with `--json`, gave.
fn ran(output: &Output) -> Ran {
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    let document = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("no JSON ({error}): {stderr}"));
    Ran {
        code: output.status.code().unwrap(),
        document,
        stderr,
    }
}

/// Adds each file under `dir` that holds [`VALUE`] to `found`.
fn holding(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            holding(&path, found);
        } else if kind.is_file()
            && String::from_utf8_lossy(&fs::read(&path).unwrap_or_default()).contains(VALUE)
        {
            found.push(path);
        }
    }
}

/// Waits until `met`, or panics naming `what` after 30 seconds.
fn until(what: &str, met: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !met() {
        assert!(Instant::now() < deadline, "waited 30 seconds until {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sends `signal` to `child` and returns the signal that ended it and how
/// long it took.
fn signalled(mut child: Child, signal: &str) -> (Option<i32>, Duration) {
    let started = Instant::now();
    let sent = Command::new("/bin/kill")
        .args([signal, &child.id().to_string()])
        .status();
    assert!(sent.unwrap().success());
    let ended = child.wait().unwrap();
    (ended.signal(), started.elapsed())
}

/// Two units that read a secret each, and one that reads none.
fn api_worker_and_web() -> Setup {
    Setup::new(
        &[reader("api", ""), reader("worker", ""), unit("web", "")].concat(),
        &[
            (
                "api",
                spec(&[("DATABASE_URL", "required"), ("STRIPE_KEY", "required")]),
            ),
            ("worker", spec(&[("QUEUE_TOKEN", "required")])),
        ],
    )
}

/// The unit `api`, which reads a secret and needs `db`, and the unit `web`,
/// which reads none and needs `cache`.
fn two_with_dependencies() -> Setup {
    Setup::new(
        &[
            unit("db", ""),
            unit("cache", ""),
            reader("api", "\"db\""),
            unit("web", "depends_on = [\"cache\"]"),
        ]
        .concat(),
        &[("api", spec(&[("DATABASE_URL", "required")]))],
    )
}

/// Returns `names` with the state `running`.
fn running(names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .map(|name| ((*name).to_owned(), "running".to_owned()))
        .collect()
}

/// Returns `names`, each as the key of a failure with the code `code`.
fn failed(code: &str, names: &[&str]) -> Vec<(String, String)> {
    names
        .iter()
        .map(|name| (code.to_owned(), (*name).to_owned()))
        .collect()
}

#[test]
fn up_reads_every_secret_before_the_first_build() {
    let setup = api_worker_and_web();
    setup.approve(&[]);

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 0, "{}", up.document);
    assert_eq!(
        setup.events(),
        ["op", "op", "build api", "build web", "build worker"]
    );
    assert!(
        up.stderr.starts_with("mxv: reading the secrets of api and worker before the builds; 1Password may ask you to unlock it within 20 seconds.\n"),
        "{}",
        up.stderr
    );
    let seen = fs::read_to_string(setup.checkout().join("worker.env")).unwrap();
    assert!(seen.contains("QUEUE_TOKEN=made-up-value\n"), "{seen}");
}

#[test]
fn a_person_at_a_terminal_has_two_minutes_and_a_run_without_input_has_20_seconds() {
    let setup = api_worker_and_web();
    setup.approve(&[]);
    grants::grant_all(&setup.root().join("state/mxv"));
    for (more, wait) in [(None, "2 minutes"), (Some("--no-input"), "20 seconds")] {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(["up", "-w", NAME].map(str::to_owned));
        words.extend(more.map(str::to_owned));

        let output = setup.program("script").args(script_args(&words)).output();

        let text = String::from_utf8(output.unwrap().stdout).unwrap();
        let line = format!("1Password may ask you to unlock it within {wait}.");
        assert!(text.contains(&line), "{text}");
        let _ = setup.mxv(&["down", "-w", NAME]);
    }
}

#[test]
fn the_build_receives_no_secret_variable() {
    let setup = api_worker_and_web();
    setup.approve(&[]);

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 0, "{}", up.document);
    for unit in ["api", "worker", "web"] {
        let seen = fs::read_to_string(setup.checkout().join(format!("{unit}.build"))).unwrap();
        for hidden in [VALUE, "DATABASE_URL", "STRIPE_KEY", "QUEUE_TOKEN"] {
            assert!(!seen.contains(hidden), "{hidden} in {seen}");
        }
    }
}

#[test]
fn up_names_every_missing_secret_of_every_unit_before_the_first_build() {
    let setup = Setup::new(
        &[
            reader("api", ""),
            reader("worker", ""),
            unit("web", "").replace("echo build", "echo BUILDING >&2; echo build"),
        ]
        .concat(),
        &[
            (
                "api",
                spec(&[("DATABASE_URL", "required"), ("STRIPE_KEY", "optional")]),
            ),
            ("worker", spec(&[("QUEUE_TOKEN", "optional")])),
        ],
    );

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 1, "{}", up.document);
    let expected = "warning: no person approved 2 secrets of api, so it does not start: DATABASE_URL from \"op://acme-staging/shop/DATABASE_URL\" in 1password; STRIPE_KEY from \"op://acme-staging/shop/STRIPE_KEY\" in 1password.\nwarning: no person approved 1 secret of worker, so it starts without it: QUEUE_TOKEN from \"op://acme-staging/shop/QUEUE_TOKEN\" in 1password.\n";
    let (before, _) = up.stderr.split_once("BUILDING").unwrap();
    assert!(before.contains(expected), "{}", up.stderr);
    assert_eq!(setup.events(), ["build web", "build worker"]);
    assert_eq!(up.states(), running(&["web", "worker"]));
    assert_eq!(up.failures(), failed("mxv::secret::not_granted", &["api"]));
    let failure = &up.document["failures"][0];
    for variable in ["DATABASE_URL", "STRIPE_KEY"] {
        let message = failure["message"].as_str().unwrap();
        assert!(message.contains(variable), "{message}");
    }
    let repair = failure["recovery"]["repair"].as_str().unwrap();
    assert!(
        repair.starts_with("only a person can do this, so do not retry: let a person at a terminal read and answer it, because "),
        "{repair}"
    );
    assert_eq!(
        failure["recovery"]["then"]["call"], "mxv up --workspace cart api",
        "{failure}"
    );
}

#[test]
fn a_missing_approval_prints_the_escapes_of_its_reference() {
    let spec = spec(&[("DATABASE_URL", "required")]).replace("shop", "sh\\u202Eop");
    let setup = Setup::new(&reader("api", ""), &[("api", spec)]);

    let up = setup.mxv(&["up", "-w", NAME]);

    assert!(up.stderr.contains("sh\\u{202e}op"), "{}", up.stderr);
    assert!(!up.stderr.contains('\u{202e}'), "{:?}", up.stderr);
}

#[test]
fn up_of_a_refused_unit_starts_none_of_its_dependencies_and_builds_nothing() {
    let setup = two_with_dependencies();

    let up = setup.mxv(&["up", "-w", NAME, "api"]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(setup.events(), Vec::<String>::new());
    assert_eq!(up.states(), []);
    assert_eq!(up.failures(), failed("mxv::secret::not_granted", &["api"]));
    assert!(
        up.stderr.contains(
            "mxv: every unit that the command names is refused, so mxv builds and starts nothing.\n"
        ),
        "{}",
        up.stderr
    );
    assert_eq!(
        up.last_line(),
        "mxv: api did not start, and nothing of the workspace cart runs."
    );
    let status = setup.mxv(&["status", "-w", NAME]);
    assert!(
        status.states().iter().all(|(_, state)| state != "running"),
        "{}",
        status.document
    );
}

#[test]
fn up_of_a_refused_and_a_covered_unit_starts_what_the_covered_one_needs() {
    let setup = two_with_dependencies();

    let up = setup.mxv(&["up", "-w", NAME, "api", "web"]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(setup.events(), ["build cache", "build web"]);
    assert_eq!(up.states(), running(&["cache", "web"]));
    assert_eq!(up.failures(), failed("mxv::secret::not_granted", &["api"]));
}

#[test]
fn up_without_names_still_starts_every_other_unit() {
    let setup = two_with_dependencies();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 1, "{}", up.document);
    let mut states = up.states();
    states.sort();
    assert_eq!(states, running(&["cache", "db", "web"]));
    assert_eq!(up.failures(), failed("mxv::secret::not_granted", &["api"]));
}

#[test]
fn the_last_line_names_what_runs_and_the_down_that_stops_it() {
    let setup = two_with_dependencies();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(
        up.last_line(),
        "mxv: api did not start. cache, db and web run, and `mxv down --workspace cart cache db web` stops them."
    );
    let line = up.last_line().split('`').nth(1).unwrap();
    let words: Vec<&str> = line.split(' ').skip(1).collect();
    let down = setup.mxv(&words);
    assert_eq!(down.code, 0, "{}", down.document);
    let status = setup.mxv(&["status", "-w", NAME]);
    assert!(
        status.states().iter().all(|(_, state)| state != "running"),
        "{}",
        status.document
    );
}

#[test]
fn a_permission_refusal_lists_the_missing_secrets_too() {
    let setup = two_with_dependencies();

    let up = setup.ungranted(&["up", "-w", NAME, "api"]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(up.document["code"], "mxv::permissions::not_granted");
    let message = up.document["message"].as_str().unwrap();
    let secret = "reads DATABASE_URL from \"op://acme-staging/shop/DATABASE_URL\" in 1password";
    let marked = format!("; api, outside the sandbox, {secret}");
    assert!(message.contains(&marked), "{message}");
    assert_eq!(
        up.document["fields"]["secrets"],
        serde_json::json!([format!("api {secret}")])
    );
    assert_eq!(setup.events(), Vec::<String>::new());
}

#[test]
fn a_unit_whose_secret_cannot_be_read_is_not_built() {
    let setup = two_with_dependencies();
    setup.approve(&[]);
    setup.op("echo '[ERROR] \"shop\" isn'\"'\"'t an item.' >&2\nexit 1");

    let up = setup.mxv(&["up", "-w", NAME, "api", "web"]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(setup.events(), ["op", "build cache", "build web"]);
    assert_eq!(up.states(), running(&["cache", "web"]));
    assert_eq!(up.failures(), failed("mxv::secret::unavailable", &["api"]));
}

#[test]
fn no_file_under_the_state_and_data_directories_holds_a_value_while_a_build_runs() {
    let web = unit("web", "").replace(
        "echo build",
        "touch building; while [ ! -e go ]; do sleep 0.05; done; echo build",
    );
    let setup = Setup::new(
        &[reader("api", ""), web].concat(),
        &[("api", spec(&[("DATABASE_URL", "required")]))],
    );
    setup.approve(&[]);
    let mut up = setup.asking(&["up", "-w", NAME], 1);
    until("the build runs", || {
        setup.checkout().join("building").exists()
    });

    let during = setup.files_with_a_value();
    fs::write(setup.checkout().join("go"), "").unwrap();

    assert!(up.wait().unwrap().success());
    assert_eq!(during, Vec::<PathBuf>::new());
    assert_eq!(setup.files_with_a_value(), Vec::<PathBuf>::new());
    let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
    assert!(seen.contains(VALUE), "the control: {seen}");
}

#[test]
fn a_refused_unlock_runs_op_once_for_all_units() {
    for line in [
        "authorization prompt dismissed, please try again",
        "you are not currently signed in",
        "sign in to continue",
        "authorization timeout",
    ] {
        let setup = api_worker_and_web();
        setup.approve(&[]);
        setup.op(&format!(
            "echo '[ERROR] 2026/12/24 07:00:00 {line}' >&2\nexit 1"
        ));

        let up = setup.mxv(&["up", "-w", NAME]);

        assert_eq!(up.code, 1, "{}", up.document);
        assert_eq!(setup.events(), ["op", "build web"], "{line}");
        assert_eq!(up.states(), running(&["web"]), "{line}");
        assert_eq!(
            up.failures(),
            failed("mxv::secret::unavailable", &["api", "worker"]),
            "{line}"
        );
    }
}

#[test]
fn a_kill_during_the_secret_read_leaves_nothing_built_and_no_value_on_disk() {
    let setup = api_worker_and_web();
    setup.approve(&[]);
    let pid = setup.root().join("op.pid");
    setup.op(&format!("echo $$ > '{}'\nexec sleep 30", pid.display()));
    let up = setup.asking(&["up", "-w", NAME], 1);
    until("op writes its id", || {
        fs::read_to_string(&pid).is_ok_and(|text| text.ends_with('\n'))
    });

    let (signal, _) = signalled(up, "-KILL");

    let op = fs::read_to_string(&pid).unwrap();
    let _ = Command::new("/bin/kill").arg(op.trim()).status();
    assert_eq!(signal, Some(9));
    assert_eq!(setup.events(), ["op"]);
    assert_eq!(setup.files_with_a_value(), Vec::<PathBuf>::new());
    let status = setup.mxv(&["status", "-w", NAME]);
    assert!(
        status.states().iter().all(|(_, state)| state != "running"),
        "{}",
        status.document
    );
    setup.op(WORKS);
    let again = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(again.code, 0, "{}", again.document);
}

#[test]
fn an_interrupt_ends_the_wait_for_the_unlock_at_once() {
    let setup = api_worker_and_web();
    setup.approve(&[]);
    setup.op("exec sleep 15");
    let up = setup.asking(&["up", "-w", NAME], 1);

    let (signal, waited) = signalled(up, "-INT");

    assert_eq!(signal, Some(2));
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    assert_eq!(setup.events(), ["op"]);
}

#[test]
fn a_failed_build_starts_nothing_and_holds_no_value() {
    let web = unit("web", "").replace("env > web.build", "exit 3");
    let setup = Setup::new(
        &[reader("api", ""), web].concat(),
        &[("api", spec(&[("DATABASE_URL", "required")]))],
    );
    setup.approve(&[]);

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(up.document["code"], "mxv::build::failed");
    assert_eq!(setup.events(), ["op", "build api", "build web"]);
    assert!(!setup.checkout().join("api.env").exists());
    assert_eq!(setup.files_with_a_value(), Vec::<PathBuf>::new());
    assert!(!up.stderr.contains(VALUE), "{}", up.stderr);
    assert!(!up.document.to_string().contains(VALUE), "{}", up.document);
}

/// The unit `api`, which reads a secret and ends once the build of `web`
/// writes the file `stop`. The build does that only when `end` exists.
fn api_that_ends_during_a_build() -> Setup {
    let api = "[processes.api]\nargv = [\"sh\", \"-c\", \"env > api.env; echo ready; while [ ! -e stop ]; do sleep 0.05; done\"]\nready = { log = \"^ready$\" }\nstarmap = \"api.toml\"\n";
    let web = "[processes.web]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\nbuild = [\"sh\", \"-c\", \"if [ -e end ]; then rm end api.env; touch stop; sleep 1; rm stop; fi; echo build web >> $EVENTS\"]\n";
    let setup = Setup::new(
        &[api, web].concat(),
        &[("api", spec(&[("DATABASE_URL", "required")]))],
    );
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    setup.forget_events();
    fs::write(setup.checkout().join("end"), "").unwrap();
    setup
}

#[test]
fn a_unit_that_ends_during_the_build_gets_its_secret_before_it_starts() {
    let setup = api_that_ends_during_a_build();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 0, "{}", up.document);
    assert_eq!(setup.events(), ["build web", "op"]);
    let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
    assert!(seen.contains("DATABASE_URL=made-up-value\n"), "{seen}");
}

#[test]
fn a_unit_that_ends_during_the_build_and_cannot_be_read_is_withheld_alone() {
    let setup = api_that_ends_during_a_build();
    setup.op(DISMISSED);

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 1, "{}", up.document);
    assert_eq!(up.states(), running(&["web"]));
    assert_eq!(up.failures(), failed("mxv::secret::unavailable", &["api"]));
}

#[test]
fn an_interrupt_ends_a_read_after_the_builds_at_once_and_starts_nothing() {
    let setup = api_that_ends_during_a_build();
    setup.op("exec sleep 15");
    let up = setup.asking(&["up", "-w", NAME], 1);

    let (signal, waited) = signalled(up, "-INT");

    assert_eq!(signal, Some(2));
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    assert!(!setup.checkout().join("api.env").exists());
}

#[test]
fn a_restart_whose_unlock_fails_leaves_the_unit_running() {
    let setup = two_with_dependencies();
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    let (api, web) = (setup.pid("api"), setup.pid("web"));
    setup.op(DISMISSED);

    let restart = setup.mxv(&["restart", "-w", NAME]);

    assert_eq!(restart.code, 1, "{}", restart.document);
    assert_eq!(setup.pid("api"), api, "api kept running");
    assert_ne!(setup.pid("web"), web, "web restarted");
    let failure = &restart.document["failures"][0];
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{failure}");
    let message = failure["message"].as_str().unwrap();
    assert!(
        message.ends_with("so mxv did not restart api, which still runs"),
        "{message}"
    );
    assert_eq!(
        failure["recovery"]["then"]["call"],
        "mxv restart --workspace cart api"
    );
    assert_eq!(
        restart.last_line(),
        "mxv: api did not restart. api, cache, db and web run, and `mxv down --workspace cart api cache db web` stops them."
    );
}

#[test]
fn a_restart_of_a_refused_unit_alone_stops_and_builds_nothing() {
    let setup = two_with_dependencies();
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    let before: Vec<u64> = ["api", "cache", "db", "web"]
        .map(|name| setup.pid(name))
        .into();
    setup.forget_events();
    setup.op(DISMISSED);

    let restart = setup.mxv(&["restart", "-w", NAME, "api"]);

    assert_eq!(restart.code, 1, "{}", restart.document);
    assert_eq!(setup.events(), ["op"]);
    let after: Vec<u64> = ["api", "cache", "db", "web"]
        .map(|name| setup.pid(name))
        .into();
    assert_eq!(after, before);
}

#[test]
fn a_restart_reads_the_secret_of_a_unit_that_runs_before_it_stops_it() {
    let setup = two_with_dependencies();
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    setup.forget_events();
    fs::remove_file(setup.checkout().join("api.env")).unwrap();

    let restart = setup.mxv(&["restart", "-w", NAME, "api"]);

    assert_eq!(restart.code, 0, "{}", restart.document);
    assert_eq!(setup.events(), ["op", "build db", "build api"]);
    let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
    assert!(seen.contains("DATABASE_URL=made-up-value\n"), "{seen}");
}

#[test]
fn up_of_services_alone_reads_no_secret_and_prints_no_line_about_one() {
    let setup = Setup::new(
        &[
            "[service.store]\nkind = \"dynamodb\"\ntables.mxv-test-items = { hash = \"pk:S\" }\n",
            &reader("api", ""),
        ]
        .concat(),
        &[("api", spec(&[("DATABASE_URL", "required")]))],
    );
    for approved in [false, true] {
        if approved {
            setup.approve(&[]);
        }

        let up = setup.mxv(&["up", "-w", NAME, "mxv-aws"]);

        assert_eq!(up.code, 0, "{}", up.document);
        assert_eq!(setup.events(), Vec::<String>::new());
        for word in ["secret", "1Password", "did not start", "mxv down"] {
            assert!(!up.stderr.contains(word), "{word} in {}", up.stderr);
        }
    }
}

#[test]
fn an_aws_profile_is_read_again_after_a_build() {
    let source = "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n";
    let spec = "[variables.AWS_ACCESS_KEY_ID]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";
    let setup = Setup::new(
        &[&reader("api", ""), source].concat(),
        &[("api", spec.to_owned())],
    );
    setup.approve(&[]);
    // The profile gives the number of events so far, which a build raises.
    let (aws, events) = (setup.root().join("bin/aws"), setup.root().join("events"));
    let count = format!(
        "$(cat '{}' 2>/dev/null | wc -l | tr -d ' ')",
        events.display()
    );
    let script = format!(
        "#!/bin/sh\nprintf '{{\"AccessKeyId\": \"key-%s\", \"SecretAccessKey\": \"none\"}}' \"{count}\"\n"
    );
    fs::write(&aws, script).unwrap();
    fs::set_permissions(&aws, fs::Permissions::from_mode(0o755)).unwrap();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 0, "{}", up.document);
    let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
    assert!(seen.contains("AWS_ACCESS_KEY_ID=key-1\n"), "{seen}");
}

#[test]
fn startable_after_reclaim_treats_the_marked_units_as_named() {
    let setup = two_with_dependencies();
    let store = Store::new(setup.root().join("state/mxv/workspaces"));
    let mark = |names: &[&str]| {
        let mut workspace = store.read(&NAME.parse().unwrap()).unwrap().unwrap();
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        workspace.reclaimed = Some(multiverse::Reclaimed::new(names));
        store.update(&mut workspace).unwrap();
    };
    mark(&["api"]);

    let refused = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(refused.code, 1, "{}", refused.document);
    assert_eq!(setup.events(), Vec::<String>::new());
    assert!(
        refused.stderr.contains("mxv: every unit that `mxv reclaim` stopped is refused, so mxv builds and starts nothing.\n"),
        "{}",
        refused.stderr
    );
    let workspace = store.read(&NAME.parse().unwrap()).unwrap().unwrap();
    assert!(workspace.reclaimed.is_some(), "the mark stays");

    mark(&["api", "web"]);
    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.states(), running(&["cache", "web"]));
    assert_eq!(setup.events(), ["build cache", "build web"]);
}

/// The verbs that start units.
const VERBS: [&str; 2] = ["up", "restart"];

/// The secret of `api` in [`changed_during_a_build`].
const ONE: [(&str, &str); 1] = [("DATABASE_URL", "required")];

/// The two units `api`, which reads the secrets of `secrets` and whose build
/// waits for the file `go`, and `web`, which reads none.
fn gated(secrets: String) -> Setup {
    let api = reader("api", "").replace(
        "echo build",
        "touch building; while [ ! -e go ]; do sleep 0.05; done; echo build",
    );
    Setup::new(&[api, unit("web", "")].concat(), &[("api", secrets)])
}

/// Runs `mxv` with `verb` in `setup`, of [`gated`], and `act` while the build of
/// `api` waits. A `restart` finds both units running. Returns what the run gave
/// and the process id that `api` had before.
fn changed_during_a_build(setup: &Setup, verb: &str, act: impl FnOnce()) -> (Ran, Option<u64>) {
    let file = |name: &str| setup.checkout().join(name);
    let before = (verb == "restart").then(|| {
        fs::write(file("go"), "").unwrap();
        let up = setup.mxv(&["up", "-w", NAME]);
        assert_eq!(up.code, 0, "{}", up.document);
        for name in ["go", "building", "api.env"] {
            fs::remove_file(file(name)).unwrap();
        }
        setup.pid("api")
    });
    setup.forget_events();
    let args = [verb, "-w", NAME, "--json"];
    grants::before(&setup.root().join("state/mxv"), &args);
    let mut command = setup.command(&args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = command.spawn().unwrap();
    until("the build runs", || file("building").exists());
    act();
    fs::write(file("go"), "").unwrap();
    (ran(&child.wait_with_output().unwrap()), before)
}

/// Asserts that the run of `verb` left out `api` alone, for want of an approval
/// of `missing`, and that `api` received nothing. A unit that ran before keeps
/// the process id `before`.
fn api_is_not_granted(
    setup: &Setup,
    verb: &str,
    (run, before): &(Ran, Option<u64>),
    missing: &str,
) {
    assert_eq!(run.code, 1, "{verb}: {}", run.document);
    assert_eq!(run.states(), running(&["web"]), "{verb}");
    assert_eq!(
        run.failures(),
        failed("mxv::secret::not_granted", &["api"]),
        "{verb}"
    );
    let line = format!(
        "warning: no person approved 1 secret of api, so it does not {}: {missing} from ",
        if verb == "up" { "start" } else { "restart" }
    );
    assert!(run.stderr.contains(&line), "{verb}: {}", run.stderr);
    assert!(!setup.checkout().join("api.env").exists(), "{verb}");
    if let Some(before) = before {
        assert_eq!(setup.pid("api"), *before, "{verb}: api kept running");
    }
}

#[test]
fn an_approval_revoked_during_a_build_keeps_the_unit_from_starting() {
    for verb in VERBS {
        let setup = gated(spec(&ONE));
        setup.approve(&[]);

        let run = changed_during_a_build(&setup, verb, || {
            let revoked = setup.command(&["revoke", NAME, "--yes"]).output();
            assert!(revoked.as_ref().unwrap().status.success(), "{revoked:?}");
        });

        api_is_not_granted(&setup, verb, &run, "DATABASE_URL");
        assert_eq!(setup.events(), ["op", "build api", "build web"], "{verb}");
    }
}

#[test]
fn a_reference_that_changes_during_a_build_without_an_approval_keeps_the_unit_from_starting() {
    for verb in VERBS {
        let setup = gated(spec(&ONE));
        setup.approve(&[]);

        let run = changed_during_a_build(&setup, verb, || {
            let other = spec(&ONE).replace("/shop/", "/other/");
            fs::write(setup.checkout().join("api.toml"), other).unwrap();
        });

        api_is_not_granted(&setup, verb, &run, "DATABASE_URL");
        assert!(
            run.0
                .stderr
                .contains("op://acme-staging/other/DATABASE_URL")
        );
        assert_eq!(setup.events(), ["op", "build api", "build web"], "{verb}");
    }
}

#[test]
fn a_required_secret_that_a_build_adds_without_an_approval_keeps_the_unit_from_starting() {
    for verb in VERBS {
        let setup = gated(spec(&ONE));
        setup.approve(&[]);

        let run = changed_during_a_build(&setup, verb, || {
            let more = spec(&[("DATABASE_URL", "required"), ("NEW_SECRET", "required")]);
            fs::write(setup.checkout().join("api.toml"), more).unwrap();
        });

        api_is_not_granted(&setup, verb, &run, "NEW_SECRET");
    }
}

#[test]
fn an_approved_reference_that_changes_during_a_build_is_read_again_and_no_other() {
    for verb in VERBS {
        let both = spec(&[("DATABASE_URL", "required"), ("STRIPE_KEY", "required")]);
        let other = both.replace("/shop/DATABASE_URL", "/other/DATABASE_URL");
        let setup = gated(other.clone());
        setup.approve(&[]);
        let file = setup.checkout().join("api.toml");
        fs::write(&file, &both).unwrap();
        setup.approve(&[]);

        let (run, _) = changed_during_a_build(&setup, verb, || {
            fs::write(&file, &other).unwrap();
            // A read of any other reference fails.
            setup.op("case \"$4\" in\n  op://acme-staging/other/DATABASE_URL) printf 'the-later-value' ;;\n  *) exit 1 ;;\nesac");
        });

        assert_eq!(run.code, 0, "{verb}: {}", run.document);
        let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
        assert!(seen.contains("DATABASE_URL=the-later-value\n"), "{seen}");
        assert!(seen.contains("STRIPE_KEY=made-up-value-"), "{seen}");
        assert_eq!(
            setup.events(),
            ["op", "build api", "build web", "op"],
            "{verb}"
        );
    }
}

#[test]
fn a_starmap_file_that_changes_while_a_restart_stops_the_unit_keeps_it_from_starting() {
    // `api` writes another file over its starmap file when it is stopped.
    let api = "[processes.api]\nargv = [\"sh\", \"-c\", \"trap 'cp other.toml api.toml; exit 0' TERM; env > api.env; echo ready; while :; do sleep 0.05; done\"]\nready = { log = \"^ready$\" }\nstarmap = \"api.toml\"\n";
    let other = spec(&ONE).replace("/shop/", "/other/");
    let setup = Setup::new(api, &[("api", other.clone()), ("other", other)]);
    setup.approve(&[]);
    let env = setup.checkout().join("api.env");
    fs::write(setup.checkout().join("api.toml"), spec(&ONE)).unwrap();
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    fs::remove_file(&env).unwrap();

    let restart = setup.mxv(&["restart", "-w", NAME]);

    assert_eq!(restart.code, 1, "{}", restart.document);
    assert_eq!(
        restart.failures(),
        failed("mxv::secret::unavailable", &["api"])
    );
    let failure = &restart.document["failures"][0];
    let message = failure["message"].as_str().unwrap();
    assert!(
        message.ends_with("changed after mxv read them, so mxv did not start api"),
        "{message}"
    );
    assert_eq!(failure["recovery"]["then"]["kind"], "run", "{failure}");
    assert!(!env.exists());
    let again = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(again.code, 0, "{}", again.document);
}

#[test]
fn a_unit_that_starts_with_the_first_aws_credentials_has_a_warning() {
    let source = "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n";
    let spec = "[variables.AWS_ACCESS_KEY_ID]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";
    let setup = Setup::new(
        &[&reader("api", ""), source].concat(),
        &[("api", spec.to_owned())],
    );
    setup.approve(&[]);
    // The profile fails once a build has run.
    let (aws, events) = (setup.root().join("bin/aws"), setup.root().join("events"));
    let script = format!(
        "#!/bin/sh\nif [ -e '{}' ]; then echo LEAKED >&2; exit 255; fi\nprintf '{{\"AccessKeyId\": \"key-1\", \"SecretAccessKey\": \"none\"}}'\n",
        events.display()
    );
    fs::write(&aws, script).unwrap();
    fs::set_permissions(&aws, fs::Permissions::from_mode(0o755)).unwrap();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert_eq!(up.code, 0, "{}", up.document);
    let notes = up.document["data"][0]["notes"].to_string();
    assert!(
        notes.contains("could not read the AWS profile deploy again after the builds, so api starts with the credentials read before the builds")
            && notes.contains("`aws sso login --profile deploy`"),
        "{}",
        up.document
    );
    assert!(!up.document.to_string().contains("LEAKED"));
    let seen = fs::read_to_string(setup.checkout().join("api.env")).unwrap();
    assert!(seen.contains("AWS_ACCESS_KEY_ID=key-1\n"), "{seen}");
}

#[test]
fn the_warning_of_a_missing_approval_says_what_becomes_of_the_unit() {
    let setup = Setup::new(
        &[
            reader("db", ""),
            reader("api", "\"db\""),
            reader("jobs", "\"api\""),
        ]
        .concat(),
        &[
            ("db", spec(&[("DB_NOTE", "optional")])),
            ("api", spec(&ONE)),
            ("jobs", spec(&[("JOBS_NOTE", "optional")])),
        ],
    );

    let named = setup.mxv(&["up", "-w", NAME, "api"]);
    let every = setup.mxv(&["up", "-w", NAME]);

    let says = |run: &Ran, line: &str| assert!(run.stderr.contains(line), "{}", run.stderr);
    says(
        &named,
        "1 secret of db, which does not start for another reason: ",
    );
    says(&named, "1 secret of api, so it does not start: ");
    says(&every, "1 secret of db, so it starts without it: ");
    says(
        &every,
        "1 secret of jobs, which does not start for another reason: ",
    );
}

#[test]
fn the_warning_of_a_unit_that_keeps_running_says_so() {
    let setup = Setup::new(&reader("api", ""), &[("api", spec(&ONE))]);
    setup.approve(&[]);
    let up = setup.mxv(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.document);
    let before = setup.pid("api");
    let more = spec(&[("DATABASE_URL", "required"), ("NEW_SECRET", "required")]);
    fs::write(setup.checkout().join("api.toml"), more).unwrap();

    let up = setup.mxv(&["up", "-w", NAME]);

    assert!(
        up.stderr
            .contains("1 secret of api, so it keeps running as it is: NEW_SECRET from "),
        "{}",
        up.stderr
    );
    assert_eq!(setup.pid("api"), before);
}
