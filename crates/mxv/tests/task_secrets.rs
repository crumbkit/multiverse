//! End-to-end tests of the secrets that a task of `mxv.toml` names, from the
//! question that approves them to the environment of the task.
//!
//! No test reads a real store. A fake `op`, first on `PATH`, answers each read
//! with a made-up value or fails, and appends what it was asked to the file
//! `asked`. A person's yes is typed at a pseudo-terminal, as a person types it,
//! so no test approves a secret in another way than mxv offers.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the files that a person would, start mxv and wait for it"
)]

#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/grants.rs"]
#[expect(
    dead_code,
    reason = "each test grants the permissions when it needs them"
)]
mod grants;
#[path = "support/held_lock.rs"]
#[expect(
    dead_code,
    reason = "the tests hold the lock and leave the workspace's record"
)]
mod held_lock;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "the tests type an answer, which `script` cannot do"
)]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::terminal::script_args;
use crate::test_ports::PortBlock;

/// The workspace of each test.
const NAME: &str = "cart";

/// The value that the fake `op` gives for the reference of `DATABASE_URL`.
const VALUE: &str = "made-up-value-acme/shop/DATABASE_URL";

/// The body of an `op` that gives each reference a value that names it: `op
/// read` one, and `op inject` one for each placeholder of its standard input.
const WORKS: &str = "case \"$1\" in\n  inject) tee -a \"$ASKED\" | sed -e 's#{{ op://\\([^ ]*\\) }}#made-up-value-\\1#g' ;;\n  *) for last; do :; done; printf '%s' \"made-up-value-${last#op://}\" ;;\nesac";

/// The body of an `op` whose prompt the person dismissed.
const DISMISSED: &str = "echo '[ERROR] 2026/12/24 07:00:00 authorization prompt dismissed, please try again' >&2\nexit 1";

/// A service that mxv serves itself, so that no test needs another program.
const STORE: &str = "[service.store]\nkind = \"dynamodb\"\ntables.items = { hash = \"pk:S\" }\nenv = { STORE_TABLE = \"{table.items}\" }\n\n";

/// Returns the declaration of the variable `name`, whose source has the keys
/// `source`, and which `unset` says is required or optional.
fn variable(name: &str, unset: &str, source: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"withheld\"\n{source}\n\n"
    )
}

/// Returns the declaration of the secret `name`, which 1Password holds.
fn secret(name: &str, unset: &str) -> String {
    let source =
        format!("source = \"secret\"\nbind = {{ one-password = \"op://acme/shop/{name}\" }}");
    variable(name, unset, &source)
}

/// Returns the task `name`, whose `sh -c` runs `script`, with the keys `more`.
fn task(name: &str, script: &str, more: &str) -> String {
    format!("[tasks.{name}]\nargv = [\"sh\", \"-c\", {script:?}, \"task\"]\ngate = false\n{more}\n")
}

/// Returns the task `report`, which writes its environment to `seen` and lists
/// `secrets`.
fn report(secrets: &str) -> String {
    task("report", "env > seen", &format!("secrets = [{secrets}]"))
}

/// Returns the unit `api`, which reads the secrets of `api.toml`.
fn api() -> String {
    "[processes.api]\nargv = [\"sh\", \"-c\", \"env > api.env; echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\nbuild = [\"sh\", \"-c\", \"env > api.build\"]\nstarmap = \"api.toml\"\n\n".to_owned()
}

/// What a run of mxv gave.
#[derive(Debug)]
struct Ran {
    /// The exit code.
    code: i32,
    /// What it printed: standard error alone, or at a terminal both streams.
    text: String,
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
    /// Creates the workspace with one checkout, `manifest` as its `mxv.toml`,
    /// `starmap` as its `starmap.toml`, and an `op` that works.
    fn new(manifest: &str, starmap: &str) -> Self {
        let setup = Self::empty(&["--repo", "app"]);
        setup.write("app/mxv.toml", manifest);
        setup.write("app/starmap.toml", starmap);
        setup
    }

    /// Creates the workspace with the checkouts that `repos` name.
    fn empty(repos: &[&str]) -> Self {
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
        let mut args = vec!["new", NAME, "--no-sweep"];
        args.extend(repos);
        let made = setup.run(&args);
        assert_eq!(made.code, 0, "{}", made.text);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Returns the path of `file` in the workspace.
    fn file(&self, file: &str) -> PathBuf {
        self.root().join("workspaces").join(NAME).join(file)
    }

    /// Writes `text` to the file `file` of the workspace.
    fn write(&self, file: &str, text: &str) {
        let path = self.file(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Returns the lines of the file `file` of the workspace, or none.
    fn lines(&self, file: &str) -> Vec<String> {
        let text = fs::read_to_string(self.file(file)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    /// Puts the program `name`, which runs the shell text `body`, first on
    /// `PATH`.
    fn fake(&self, name: &str, body: &str) {
        let path = self.root().join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Puts an `op` first on `PATH` that notes its arguments and then runs the
    /// shell text `body`.
    fn op(&self, body: &str) {
        let asked = self.root().join("asked");
        let asked = asked.display();
        self.fake(
            "op",
            &format!("ASKED='{asked}'\necho \"op $*\" >> \"$ASKED\"\n{body}"),
        );
    }

    /// Returns what the fake `op` was asked so far.
    fn asked(&self) -> String {
        fs::read_to_string(self.root().join("asked")).unwrap_or_default()
    }

    /// Returns how often the fake `op` ran.
    fn op_runs(&self) -> usize {
        let asked = self.asked();
        asked.lines().filter(|line| line.starts_with("op ")).count()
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

    /// Runs `mxv` with `args` without a terminal.
    fn run(&self, args: &[&str]) -> Ran {
        let output = self.command(args).output().unwrap();
        Ran {
            code: output.status.code().unwrap_or(-1),
            text: String::from_utf8(output.stderr).unwrap(),
        }
    }

    /// Runs the task `name` without a terminal.
    fn task(&self, name: &str) -> Ran {
        self.run(&["run", "-w", NAME, name])
    }

    /// Runs `mxv` with `args` and `--json` and returns its document.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.command(args).arg("--json").output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
    }

    /// Runs `mxv` with `args` at a terminal, with the variables `more`, and
    /// types each of `answers` at a question. A question without an answer left
    /// fails the test.
    fn at_terminal(&self, args: &[&str], more: &[(&str, &str)], answers: &[&str]) -> Ran {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        let mut child = self
            .program("script")
            .args(script_args(&words))
            .envs(more.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut shown, mut chunk) = (Vec::new(), [0; 4096]);
        let (mut asked, mut answers) = (0, answers.iter());
        loop {
            let count = stdout.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            shown.extend_from_slice(&chunk[..count]);
            let text = String::from_utf8_lossy(&shown);
            let questions = text.matches("? [y/N] ").count();
            if questions > asked {
                asked = questions;
                let answer = answers
                    .next()
                    .unwrap_or_else(|| panic!("no answer to {text}"));
                writeln!(stdin, "{answer}").unwrap();
            }
        }
        drop(stdin);
        let code = child.wait().unwrap().code().unwrap_or(-1);
        let text = String::from_utf8_lossy(&shown).replace("\r\n", "\n");
        assert!(answers.next().is_none(), "asked {asked}: {text}");
        Ran { code, text }
    }

    /// Approves everything that the workspace waits for, at a terminal.
    fn approve(&self) -> String {
        let granted = self.at_terminal(&["grant", NAME], &[], &["y"]);
        assert_eq!(granted.code, 0, "{}", granted.text);
        granted.text
    }

    /// Returns the secret grant files.
    fn grant_files(&self) -> Vec<PathBuf> {
        let dir = self.root().join("state/mxv/phase/grants");
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        files.retain(|path| path.to_string_lossy().ends_with(".secrets.json"));
        files
    }

    /// Returns the one secret grant file as JSON.
    fn grant(&self) -> Value {
        let files = self.grant_files();
        assert_eq!(files.len(), 1, "{files:?}");
        serde_json::from_slice(&fs::read(&files[0]).unwrap()).unwrap()
    }

    /// Returns the files that hold `text`, but for the fake programs.
    fn files_with(&self, text: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for dir in ["state", "data", "config", "cache", "home", "workspaces"] {
            holding(&self.root().join(dir), text, &mut found);
        }
        found
    }

    /// Reports whether a service of mxv's runs in the workspace.
    fn services_run(&self) -> bool {
        let status = self.json(&["status", "-w", NAME]);
        let rows = status["data"].as_array().unwrap();
        let mut services = rows.iter().filter(|row| row["name"] == "mxv-aws");
        services.any(|row| row["state"] == "running")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.command(&["down", "-w", NAME]).output();
    }
}

/// Adds each file under `dir` that holds `text` to `found`.
fn holding(dir: &Path, text: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            holding(&path, text, found);
        } else if kind.is_file()
            && String::from_utf8_lossy(&fs::read(&path).unwrap_or_default()).contains(text)
        {
            found.push(path);
        }
    }
}

/// Fails unless `ran` is the refusal of the task `report`, which lacks an
/// approval of `DATABASE_URL`, and `setup` shows that nothing happened.
fn refused(setup: &Setup, ran: &Ran) {
    assert_eq!(ran.code, 1, "{}", ran.text);
    let text = &ran.text;
    assert!(text.contains("mxv::secret::not_granted"), "{text}");
    assert!(
        text.contains("no person granted the task report the secret DATABASE_URL from \"op://acme/shop/DATABASE_URL\" in 1password, which "),
        "{text}"
    );
    assert!(text.contains("so mxv ran nothing"), "{text}");
    assert!(text.contains("mxv grant cart"), "{text}");
    assert_eq!(setup.asked(), "", "op ran");
    assert!(!setup.file("app/seen").exists(), "the task ran");
}

#[test]
fn a_granted_secret_reaches_the_task_and_no_file_holds_it() {
    // The task compares the value and writes nothing, so a file that holds it
    // is mxv's.
    let script = format!(
        "[ \"$DATABASE_URL\" = '{}' ] && exit 7",
        VALUE.replace("up-value", "up'-'value")
    );
    let manifest = task("report", &script, "secrets = [\"DATABASE_URL\"]");
    let setup = Setup::new(&manifest, &secret("DATABASE_URL", "required"));
    setup.approve();

    let ran = setup.task("report");

    assert_eq!(ran.code, 7, "{}", ran.text);
    assert_eq!(
        ran.text,
        "mxv: reading the secrets of the task report; 1Password may ask you to unlock it within 20 seconds.\n"
    );
    assert_eq!(setup.files_with(VALUE), Vec::<PathBuf>::new());
}

#[test]
fn a_task_receives_only_the_secrets_that_it_names() {
    let starmap = [
        secret("DATABASE_URL", "required"),
        secret("STRIPE_KEY", "required"),
        variable("SAVED_KEY", "required", "source = \"secret\""),
        variable("MADE_KEY", "required", "source = \"generated\""),
    ]
    .concat();
    let other = task("other", "env > other", "");
    let setup = Setup::new(&[report("\"DATABASE_URL\""), other].concat(), &starmap);
    let question = setup.approve();
    assert!(!question.contains("STRIPE_KEY"), "{question}");

    assert_eq!(setup.task("report").code, 0);
    assert_eq!(setup.task("other").code, 0);

    let seen = setup.lines("app/seen");
    assert!(seen.contains(&format!("DATABASE_URL={VALUE}")), "{seen:?}");
    for name in ["STRIPE_KEY", "SAVED_KEY", "MADE_KEY", "OP_"] {
        assert!(!seen.iter().any(|line| line.starts_with(name)), "{seen:?}");
    }
    let other = setup.lines("app/other");
    assert!(
        !other.iter().any(|line| line.contains("made-up")),
        "{other:?}"
    );
    let asked = setup.asked();
    assert!(!asked.contains("STRIPE_KEY"), "{asked}");
    assert_eq!(setup.op_runs(), 1, "{asked}");
    assert!(
        !setup.root().join("state/mxv/test-keychain").exists(),
        "a value was made"
    );
}

#[test]
fn a_task_that_needs_only_a_cache_receives_the_aws_region_that_it_lists_and_no_other_aws_variable()
{
    let manifest = format!(
        "[service.cache]\nkind = \"redis\"\n\n{}",
        task(
            "report",
            "env > seen",
            "needs = [\"cache\"]\nsecrets = [\"AWS_REGION\"]"
        )
    );
    let setup = Setup::new(&manifest, &secret("AWS_REGION", "required"));
    let server = setup.root().join("bin/redis-server");
    fs::write(
        &server,
        "#!/bin/sh\nif [ \"$*\" = --version ]; then echo 'Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64'; exit 0; fi\necho 'Ready to accept connections'; trap 'exit 0' TERM; sleep 600 & wait\n",
    )
    .unwrap();
    fs::set_permissions(&server, fs::Permissions::from_mode(0o755)).unwrap();
    setup.approve();

    let ran = setup.task("report");

    assert_eq!(ran.code, 0, "{}", ran.text);
    let aws: Vec<String> = setup
        .lines("app/seen")
        .into_iter()
        .filter(|line| line.starts_with("AWS_"))
        .collect();
    assert_eq!(aws, ["AWS_REGION=made-up-value-acme/shop/AWS_REGION"]);
}

#[test]
fn a_unit_s_grant_does_not_cover_a_task() {
    let setup = Setup::new(&api(), &secret("DATABASE_URL", "required"));
    setup.write("app/api.toml", &secret("DATABASE_URL", "required"));
    setup.approve();
    setup.write(
        "app/mxv.toml",
        &[api(), report("\"DATABASE_URL\"")].concat(),
    );

    refused(&setup, &setup.task("report"));
}

#[test]
fn a_task_s_grant_does_not_cover_a_unit() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    setup.approve();
    setup.write("app/api.toml", &secret("DATABASE_URL", "required"));
    setup.write(
        "app/mxv.toml",
        &[api(), report("\"DATABASE_URL\"")].concat(),
    );
    grants::grant_all(&setup.root().join("state/mxv"));

    let up = setup.json(&["up", "-w", NAME]);

    assert_eq!(
        up["failures"][0]["code"], "mxv::secret::not_granted",
        "{up}"
    );
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn a_task_without_a_grant_runs_nothing_and_never_runs_op() {
    let manifest = [
        STORE.to_owned(),
        report("\"DATABASE_URL\"").replace("gate = false", "gate = false\nneeds = [\"store\"]"),
    ]
    .concat();
    let setup = Setup::new(&manifest, &secret("DATABASE_URL", "required"));

    for args in [
        &["run", "-w", NAME, "report"][..],
        &["run", "-w", NAME, "--no-services", "report"],
        &["--no-input", "run", "-w", NAME, "report"],
    ] {
        let ran = setup.run(args);
        refused(&setup, &ran);
        assert!(!ran.text.contains("starting"), "{}", ran.text);
    }
    assert!(!setup.services_run());
    assert!(setup.grant_files().is_empty());
}

#[test]
fn a_mise_task_behind_a_declared_task_receives_the_secret() {
    let manifest = "[tasks.report]\nargv = [\"mise\", \"run\", \"report\"]\ngate = false\nsecrets = [\"DATABASE_URL\"]\n";
    let setup = Setup::new(manifest, &secret("DATABASE_URL", "required"));
    setup.fake(
        "mise",
        "if [ \"$1\" = tasks ]; then echo '[]'; else env > seen; fi",
    );
    setup.approve();

    let ran = setup.task("report");

    assert_eq!(ran.code, 0, "{}", ran.text);
    let seen = setup.lines("app/seen");
    assert!(seen.contains(&format!("DATABASE_URL={VALUE}")), "{seen:?}");
}

#[test]
fn grant_list_names_the_secret_of_a_task() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );

    let list = setup.json(&["grant", "--list", NAME]);
    let output = setup.command(&["grant", "--list", NAME]).output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();

    let file = setup.file("app/starmap.toml");
    let file = file.display();
    assert_eq!(
        list["data"]["repositories"][0]["secrets"],
        serde_json::json!([{
            "task": "report",
            "checkout": "app",
            "variable": "DATABASE_URL",
            "store": "1password",
            "reference": "op://acme/shop/DATABASE_URL",
            "file": file.to_string(),
            "required": true,
            "outside_sandbox": true,
        }])
    );
    assert!(
        text.contains(
            "    the task report, outside the sandbox, reads DATABASE_URL from \"op://acme/shop/DATABASE_URL\" in 1password\n    an approval of a task covers every run of it, by anyone in the workspace and with any arguments\n"
        ),
        "{text}"
    );
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn the_question_says_that_a_task_runs_outside_the_sandbox_and_what_a_yes_covers() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );

    let question = setup.approve();

    for words in [
        "the task report, outside the sandbox, reads DATABASE_URL from \"op://acme/shop/DATABASE_URL\" in 1password",
        "an approval of a task covers every run of it, by anyone in the workspace and with any arguments\n",
    ] {
        assert!(question.contains(words), "{words}: {question}");
    }
    // The terminal gives no size, so mxv breaks the line as for a narrow one.
    let words: Vec<&str> = question.split_whitespace().collect();
    assert!(
        words.join(" ").contains("A yes covers every workspace that contains \"app\", later ones too. Type d for details. Grant this? [y/N]"),
        "{question}"
    );
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn a_person_answers_at_mxv_run_and_the_task_runs() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );

    let no = setup.at_terminal(&["run", "-w", NAME, "report"], &[], &["n"]);
    refused(&setup, &no);
    assert!(setup.grant_files().is_empty());

    let yes = setup.at_terminal(&["run", "-w", NAME, "report"], &[], &["y"]);
    assert_eq!(yes.code, 0, "{}", yes.text);
    assert!(
        yes.text
            .contains("1Password may ask you to unlock it within 2 minutes."),
        "{}",
        yes.text
    );
    let seen = setup.lines("app/seen");
    assert!(seen.contains(&format!("DATABASE_URL={VALUE}")), "{seen:?}");

    let again = setup.at_terminal(&["run", "-w", NAME, "report"], &[], &[]);
    assert_eq!(again.code, 0, "{}", again.text);
}

#[test]
fn a_question_of_mxv_run_names_only_the_task_that_it_runs() {
    let manifest = [
        api(),
        report("\"DATABASE_URL\""),
        task("other", "true", "secrets = [\"STRIPE_KEY\"]"),
    ]
    .concat();
    let starmap = [
        secret("DATABASE_URL", "required"),
        secret("STRIPE_KEY", "required"),
    ]
    .concat();
    let setup = Setup::new(&manifest, &starmap);
    setup.write("app/api.toml", &secret("API_KEY", "required"));

    let yes = setup.at_terminal(&["run", "-w", NAME, "report"], &[], &["y"]);

    assert_eq!(yes.code, 0, "{}", yes.text);
    for other in ["API_KEY", "STRIPE_KEY", "api"] {
        let question = yes.text.split("? [y/N]").next().unwrap();
        assert!(!question.contains(other), "{other}: {question}");
    }
    let grant = setup.grant();
    let apps: Vec<&String> = grant["apps"].as_object().unwrap().keys().collect();
    assert_eq!(apps, ["mxv-task-report"]);
}

#[test]
fn up_does_not_ask_about_a_task() {
    let unit = "[processes.web]\nargv = [\"sleep\", \"60\"]\n\n";
    let setup = Setup::new(
        &[unit.to_owned(), report("\"DATABASE_URL\"")].concat(),
        &variable("PLAIN", "optional", "source = \"setting\"").replace("withheld", "shown"),
    );
    // The task's secret is not even declared, which `up` does not read.
    grants::grant_all(&setup.root().join("state/mxv"));

    let up = setup.at_terminal(&["up", "-w", NAME], &[], &[]);

    assert_eq!(up.code, 0, "{}", up.text);
    assert!(!up.text.contains("report"), "{}", up.text);
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn two_checkouts_of_one_repository_share_the_approval_of_a_task() {
    let setup = Setup::empty(&["--repo", "app", "--repo", "app", "--as", "second"]);
    for checkout in ["app", "second"] {
        setup.write(&format!("{checkout}/mxv.toml"), &report("\"DATABASE_URL\""));
        setup.write(
            &format!("{checkout}/starmap.toml"),
            &secret("DATABASE_URL", "required"),
        );
    }
    let refused = setup.run(&["run", "-w", NAME, "--repo", "second", "report"]);
    assert_eq!(refused.code, 1, "{}", refused.text);
    assert!(
        refused.text.contains(
            "no person granted the task report of the checkout \"second\" the secret DATABASE_URL"
        ),
        "{}",
        refused.text
    );
    assert!(!setup.file("second/seen").exists());

    let first = setup.at_terminal(&["run", "-w", NAME, "--repo", "app", "report"], &[], &["y"]);
    let second = setup.run(&["run", "-w", NAME, "--repo", "second", "report"]);

    assert_eq!(first.code, 0, "{}", first.text);
    assert!(
        first
            .text
            .contains("the task report of the checkout \"app\", outside the sandbox, reads"),
        "{}",
        first.text
    );
    assert_eq!(second.code, 0, "{}", second.text);
    assert!(setup.file("second/seen").exists());
    assert_eq!(setup.grant()["apps"].as_object().unwrap().len(), 1);
}

#[test]
fn a_task_of_the_workspace_manifest_has_an_entry_of_its_own() {
    let setup = Setup::empty(&["--repo", "app", "--repo", "app", "--as", "second"]);
    setup.write("mxv.toml", &report("\"DATABASE_URL\""));
    setup.write("starmap.toml", &secret("DATABASE_URL", "required"));
    let list = setup.json(&["grant", "--list", NAME]);
    let row = &list["data"]["repositories"][0]["secrets"][0];
    assert_eq!(row["task"], "report", "{row}");
    assert!(row.as_object().unwrap().contains_key("checkout"), "{row}");
    assert_eq!(row["checkout"], Value::Null, "{row}");
    let question = setup.approve();
    assert!(
        question.contains("the task report of the workspace manifest, outside the sandbox, reads"),
        "{question}"
    );
    assert_eq!(setup.task("report").code, 0);
    assert!(setup.file("seen").exists());

    fs::remove_file(setup.file("mxv.toml")).unwrap();
    setup.write("app/mxv.toml", &report("\"DATABASE_URL\""));
    setup.write("app/starmap.toml", &secret("DATABASE_URL", "required"));

    let ran = setup.task("report");
    assert_eq!(ran.code, 1, "{}", ran.text);
    assert!(
        ran.text.contains("mxv::secret::not_granted"),
        "{}",
        ran.text
    );
}

#[test]
fn an_agent_is_never_asked() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    for agent in [("AI_AGENT", "helper"), ("CLAUDECODE", "1")] {
        let ran = setup.at_terminal(&["run", "-w", NAME, "report"], &[agent], &[]);
        refused(&setup, &ran);
    }
    setup.approve();
    let ran = setup.at_terminal(
        &["run", "-w", NAME, "report"],
        &[("AI_AGENT", "helper")],
        &[],
    );
    assert_eq!(ran.code, 0, "{}", ran.text);
    assert!(ran.text.contains("within 20 seconds"), "{}", ran.text);
    let seen = setup.lines("app/seen");
    assert!(
        seen.iter().any(|line| line.starts_with("AI_AGENT=")),
        "{seen:?}"
    );
}

#[test]
fn an_optional_secret_without_a_grant_stays_unset_with_a_warning() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "optional"),
    );

    let ran = setup.task("report");
    let no = setup.at_terminal(&["run", "-w", NAME, "report"], &[], &["d", "n"]);

    for ran in [&ran, &no] {
        assert_eq!(ran.code, 0, "{}", ran.text);
        assert!(
            ran.text.contains("warning: the task report: could not read the secret DATABASE_URL from op://acme/shop/DATABASE_URL, because no person granted it, so mxv left it unset.\n"),
            "{}",
            ran.text
        );
    }
    assert!(
        no.text.contains(" says; it runs without it\n"),
        "{}",
        no.text
    );
    let seen = setup.lines("app/seen");
    assert!(!seen.is_empty());
    assert!(
        !seen.iter().any(|line| line.starts_with("DATABASE_URL")),
        "{seen:?}"
    );
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn exec_of_a_unit_with_secrets_names_them_and_passes_none() {
    let setup = Setup::new(&api(), "");
    let starmap = [
        secret("DATABASE_URL", "required"),
        secret("STRIPE_KEY", "required"),
        variable("MADE_KEY", "required", "source = \"generated\""),
    ];
    setup.write("app/api.toml", &starmap[..1].concat());
    setup.approve();
    let up = setup.run(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.text);
    let exec = || {
        setup.run(&[
            "exec",
            "-w",
            NAME,
            "api",
            "--",
            "sh",
            "-c",
            "env > exec.env",
        ])
    };

    let one = exec();
    assert_eq!(one.code, 0, "{}", one.text);
    assert_eq!(
        one.text,
        "mxv: this command does not receive DATABASE_URL, a secret of api. A task in mxv.toml with secrets = [\"DATABASE_URL\"] does.\n"
    );
    let env = setup.lines("app/exec.env");
    assert!(!env.is_empty());
    assert!(
        !env.iter().any(|line| line.starts_with("DATABASE_URL")),
        "{env:?}"
    );

    setup.write("app/api.toml", &starmap.concat());
    let several = exec();
    assert_eq!(
        several.text,
        "mxv: this command does not receive DATABASE_URL, MADE_KEY and STRIPE_KEY, secrets of api. A task in mxv.toml with secrets = [\"DATABASE_URL\", \"STRIPE_KEY\"] receives DATABASE_URL and STRIPE_KEY.\n"
    );
    let without = setup.run(&["exec", "-w", NAME, "--no-gate", "--", "true"]);
    assert_eq!(without.text, "");
}

#[test]
fn a_build_receives_no_secret() {
    let setup = Setup::new(
        &[api(), report("\"DATABASE_URL\"")].concat(),
        &secret("DATABASE_URL", "required"),
    );
    setup.write("app/api.toml", &secret("API_KEY", "required"));
    setup.approve();

    assert_eq!(setup.run(&["up", "-w", NAME]).code, 0);
    assert_eq!(setup.task("report").code, 0);

    let build = setup.lines("app/api.build");
    assert!(!build.is_empty());
    assert!(
        !build.iter().any(|line| line.contains("made-up")),
        "{build:?}"
    );
    let unit = setup.lines("app/api.env");
    assert!(
        !unit.iter().any(|line| line.contains("DATABASE_URL")),
        "{unit:?}"
    );
}

#[test]
fn a_yes_records_the_task_under_its_reserved_name_and_no_value() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );

    setup.approve();
    assert_eq!(setup.task("report").code, 0);

    let entries = &setup.grant()["apps"]["mxv-task-report"];
    let entry = entries[0].as_object().unwrap();
    let keys: Vec<&String> = entry.keys().collect();
    assert_eq!(entries.as_array().unwrap().len(), 1);
    assert_eq!(keys, ["variable", "store", "reference", "granted_at"]);
    assert_eq!(entry["variable"], "DATABASE_URL");
    assert_eq!(entry["store"], "1password");
    assert_eq!(entry["reference"], "op://acme/shop/DATABASE_URL");
    let text = fs::read_to_string(&setup.grant_files()[0]).unwrap();
    assert!(!text.contains("made-up"), "{text}");
}

#[test]
fn a_changed_reference_of_a_task_asks_again() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required").replace("acme/shop", "acme/old"),
    );
    setup.approve();
    assert_eq!(setup.task("report").code, 0);
    fs::remove_file(setup.file("app/seen")).unwrap();
    fs::remove_file(setup.root().join("asked")).unwrap();

    setup.write("app/starmap.toml", &secret("DATABASE_URL", "required"));
    refused(&setup, &setup.task("report"));

    // Another variable with the approved reference needs its own approval.
    let renamed =
        secret("DATABASE_URL", "required").replace("variables.DATABASE_URL", "variables.OTHER");
    setup.approve();
    setup.write("app/starmap.toml", &renamed);
    setup.write("app/mxv.toml", &report("\"OTHER\""));
    let ran = setup.task("report");
    assert_eq!(ran.code, 1, "{}", ran.text);
    assert!(ran.text.contains("the secret OTHER from"), "{}", ran.text);
    assert_eq!(setup.asked(), "", "op ran");
}

#[test]
fn revoke_removes_the_entries_of_tasks() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    setup.approve();

    let revoked = setup.run(&["revoke", NAME, "--yes"]);

    assert_eq!(revoked.code, 0, "{}", revoked.text);
    assert!(setup.grant_files().is_empty());
    refused(&setup, &setup.task("report"));
}

#[test]
fn a_store_that_refuses_starts_no_service_and_runs_no_task() {
    let manifest = [
        STORE.to_owned(),
        report("\"DATABASE_URL\", \"STRIPE_KEY\"")
            .replace("gate = false", "gate = false\nneeds = [\"store\"]"),
    ]
    .concat();
    let starmap = [
        secret("DATABASE_URL", "required"),
        secret("STRIPE_KEY", "required"),
    ]
    .concat();
    let setup = Setup::new(&manifest, &starmap);
    setup.approve();
    setup.op(DISMISSED);

    let ran = setup.run(&["run", "-w", NAME, "report", "--since", "a week"]);

    assert_eq!(ran.code, 1, "{}", ran.text);
    let text = &ran.text;
    assert!(text.contains("mxv::secret::unavailable"), "{text}");
    assert!(text.contains("of the task report from"), "{text}");
    assert!(text.contains("so mxv ran nothing"), "{text}");
    assert!(
        text.contains("mxv run --workspace cart report --since 'a week'"),
        "{text}"
    );
    assert!(!text.contains("starting"), "{text}");
    assert_eq!(setup.op_runs(), 1, "{}", setup.asked());
    let without = setup
        .run(&["run", "-w", NAME, "--no-services", "report"])
        .text;
    assert!(
        without.contains("mxv run --workspace cart --no-services report"),
        "{without}"
    );
    assert!(!setup.services_run());
    assert!(!setup.file("app/seen").exists());

    setup.op(WORKS);
    let ran = setup.task("report");
    assert_eq!(ran.code, 0, "{}", ran.text);
    assert!(setup.services_run());
    let read = ran.text.find("reading the secrets").unwrap();
    let start = ran.text.find("starting").unwrap();
    assert!(read < start, "{}", ran.text);
}

#[test]
fn an_interrupt_ends_the_wait_for_the_unlock_at_once() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    setup.approve();
    setup.op("exec sleep 15");
    let mut child = setup
        .command(&["run", "-w", NAME, "report"])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while setup.op_runs() == 0 {
        assert!(Instant::now() < deadline, "op never ran");
        std::thread::sleep(Duration::from_millis(20));
    }

    let sent = Instant::now();
    let kill = ["-INT", &child.id().to_string()];
    assert!(
        Command::new("/bin/kill")
            .args(kill)
            .status()
            .unwrap()
            .success()
    );
    let ended = child.wait().unwrap();

    assert_eq!(ended.signal(), Some(2), "{ended:?}");
    assert!(
        sent.elapsed() < Duration::from_secs(10),
        "{:?}",
        sent.elapsed()
    );
    assert!(!setup.file("app/seen").exists(), "the task ran");
}

#[test]
fn an_approval_revoked_while_a_run_waits_for_the_lock_runs_nothing() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    setup.approve();
    let state = setup.root().join("state/mxv");
    let held = held_lock::hold(&state, NAME);
    let errors = setup.root().join("errors");
    let mut child = setup
        .command(&["run", "-w", NAME, "report"])
        .stderr(fs::File::create(&errors).unwrap())
        .spawn()
        .unwrap();
    // The run says that it waits once it has waited for the usual time.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !fs::read_to_string(&errors)
        .unwrap()
        .contains("waiting for another mxv command")
    {
        assert!(Instant::now() < deadline, "mxv never waited for the lock");
        std::thread::sleep(Duration::from_millis(20));
    }

    assert_eq!(setup.run(&["revoke", NAME, "--yes"]).code, 0);
    drop(held);

    let code = child.wait().unwrap().code().unwrap();
    let text = fs::read_to_string(&errors).unwrap();
    refused(&setup, &Ran { code, text });
}

#[test]
fn an_approval_revoked_after_the_read_runs_nothing() {
    let setup = Setup::new(
        &report("\"DATABASE_URL\""),
        &secret("DATABASE_URL", "required"),
    );
    setup.approve();
    // The store gives the value, and a person revokes before the task starts.
    let revoke = format!(
        "'{}' revoke {NAME} --yes > /dev/null 2>&1",
        env!("CARGO_BIN_EXE_mxv")
    );
    setup.op(&format!("{revoke}\n{WORKS}"));

    let ran = setup.task("report");

    assert_eq!(setup.op_runs(), 1, "{}", ran.text);
    assert!(setup.grant_files().is_empty(), "the revoke failed");
    assert_eq!(ran.code, 1, "{}", ran.text);
    assert!(
        ran.text.contains("mxv::secret::not_granted"),
        "{}",
        ran.text
    );
    assert!(ran.text.contains("so mxv ran nothing"), "{}", ran.text);
    assert!(!setup.file("app/seen").exists(), "the task ran");
}

#[test]
fn exec_offers_no_task_for_a_secret_that_only_a_deployed_table_references() {
    // Only a workspace manifest marks a provider as deployed.
    let setup = Setup::new("", "");
    fs::remove_file(setup.file("app/mxv.toml")).unwrap();
    let deployed = "[deployed.auth]\nurl = \"https://auth.acme.example\"\n\n[deployed.auth.consumers.\"app/api\"]\nAPI_KEY = { secret = \"op://acme/shop/API_KEY\" }\n";
    setup.write("mxv.toml", &[api(), deployed.to_owned()].concat());
    setup.write(
        "app/api.toml",
        &variable("API_KEY", "required", "source = \"secret\""),
    );
    setup.approve();
    let up = setup.run(&["up", "-w", NAME]);
    assert_eq!(up.code, 0, "{}", up.text);

    let exec = setup.run(&["exec", "-w", NAME, "api", "--", "true"]);

    assert_eq!(
        exec.text,
        "mxv: this command does not receive API_KEY, a secret of api.\n"
    );
}

#[test]
fn a_name_that_gives_no_secret_with_a_reference_fails_and_names_the_repair() {
    let starmap = [
        variable("SAVED_KEY", "required", "source = \"secret\""),
        variable("MADE_KEY", "required", "source = \"generated\""),
    ]
    .concat();
    for name in ["SAVED_KEY", "MADE_KEY", "ABSENT_KEY"] {
        let setup = Setup::new(&report(&format!("\"{name}\"")), &starmap);

        let ran = setup.task("report");

        assert_eq!(ran.code, 1, "{}", ran.text);
        let text = &ran.text;
        assert!(text.contains("mxv::manifest::unrunnable"), "{text}");
        assert!(
            text.contains(&format!("the task `report` lists `{name}` in `secrets`")),
            "{text}"
        );
        assert!(
            text.contains(&format!("a source in `[secrets.{name}]`")),
            "{text}"
        );
        assert!(
            !setup.root().join("state/mxv/test-keychain").exists(),
            "a value was made"
        );
        assert!(!setup.file("app/seen").exists());
        let list = setup.json(&["grant", "--list", NAME]);
        let skipped = &list["data"]["skipped"][0];
        assert_eq!(skipped["workspace"], NAME, "{list}");
        assert_eq!(skipped["task"], "report", "{list}");
    }
}

#[test]
fn a_source_table_of_the_checkout_gives_a_task_its_value_once_a_person_approved_it() {
    let manifest = [
        report("\"NPM_TOKEN\""),
        "[secrets.NPM_TOKEN]\nsource = \"env\"\nvariable = \"MY_NPM_TOKEN\"\n".to_owned(),
    ]
    .concat();
    let setup = Setup::new(
        &manifest,
        &variable("NPM_TOKEN", "required", "source = \"secret\""),
    );
    let run = |setup: &Setup| {
        let mut command = setup.command(&["run", "-w", NAME, "report"]);
        let output = command.env("MY_NPM_TOKEN", "made-up-token").output();
        output.unwrap().status.code()
    };

    assert_eq!(run(&setup), Some(1));
    setup.approve();
    assert_eq!(run(&setup), Some(0));

    let seen = setup.lines("app/seen");
    assert!(
        seen.contains(&"NPM_TOKEN=made-up-token".to_owned()),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|line| line.starts_with("MY_NPM_TOKEN")),
        "{seen:?}"
    );
}

#[test]
fn a_bidirectional_override_in_a_reference_prints_escaped() {
    let starmap = secret("DATABASE_URL", "required").replace("acme/shop", "acme/sh\\u202Eop");
    let setup = Setup::new(&report("\"DATABASE_URL\""), &starmap);

    let ran = setup.task("report");
    let question = setup.approve();

    assert_eq!(ran.code, 1, "{}", ran.text);
    for text in [&ran.text, &question] {
        assert!(!text.contains('\u{202e}'), "{text}");
        assert!(text.contains("op://acme/sh"), "{text}");
    }
}
