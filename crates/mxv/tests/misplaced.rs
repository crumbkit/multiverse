//! End-to-end tests of a repository's or a workspace's name without its flag,
//! and of the refusal of a word that names no repository, which prints the
//! command with a `--repo`.
//!
//! Each test builds bare origins in a temporary directory, and git reaches
//! `github.com/<owner>/<name>` there through a `url.<base>.insteadOf` setting,
//! so no test reaches the network.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write and read the files that a person and mxv write, and time a command that must not wait"
)]

#[path = "support/held_lock.rs"]
#[expect(
    dead_code,
    reason = "these tests hold a lock, and the helper also deletes a record"
)]
mod held_lock;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests build origins of their own, and the helper builds one repository"
)]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mxv::TOOL;
use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};

/// The end of the refusal of an extra word of `mxv new`, without the steps
/// that this file is about.
const NEW_HELP: &str = "run `mxv new -h`";

/// What a refused `--repo` of a value with a `/` says, and one whose lookup
/// failed.
const PASS_A_PATH: &str = "pass --repo the path of a git repository that has a working tree";

struct Setup {
    dir: TempDir,
}

/// What a run of mxv printed.
struct Ran {
    exit: i32,
    stdout: String,
    stderr: String,
}

impl Ran {
    /// Returns the text after each `help:` of the refusal.
    fn helps(&self) -> Vec<&str> {
        let helps = self.stderr.lines();
        helps
            .filter_map(|line| line.strip_prefix("  help:  "))
            .collect()
    }
}

impl Setup {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// Returns a setup in which mxv has fetched `origins`, such as
    /// `acme/widget`, for a workspace `triage`.
    fn fetched(origins: &[&str]) -> Self {
        let setup = Self::new();
        for (index, origin) in origins.iter().enumerate() {
            setup.origin(origin);
            let folder = format!("c{index}");
            let origin = format!("github.com/{origin}");
            let args: &[&str] = if index == 0 {
                &[
                    "new",
                    "triage",
                    "--repo",
                    &origin,
                    "--as",
                    &folder,
                    "--no-sweep",
                ]
            } else {
                &["add", "-w", "triage", "--repo", &origin, "--as", &folder]
            };
            setup.done(args);
        }
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// The directory that each run starts in.
    fn here(&self) -> PathBuf {
        let here = self.root().join("here");
        fs::create_dir_all(&here).unwrap();
        here
    }

    fn mirror(&self, origin: &str) -> PathBuf {
        let mirrors = self.root().join("data/mxv/mirrors/github.com");
        mirrors.join(format!("{origin}.git"))
    }

    /// Makes the bare origin of `github.com/<name>` with one commit on `main`
    /// and the branch `topic`.
    fn origin(&self, name: &str) {
        let seed = self.root().join("seeds").join(name);
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        git(
            &seed,
            &["commit", "--quiet", "--allow-empty", "-m", "Start"],
        );
        git(&seed, &["branch", "topic"]);
        let bare = self.root().join("origins").join(format!("{name}.git"));
        fs::create_dir_all(bare.parent().unwrap()).unwrap();
        let (seed, bare) = (seed.display().to_string(), bare.display().to_string());
        git(&self.root(), &["clone", "--quiet", "--bare", &seed, &bare]);
    }

    /// Makes a repository with a working tree at `path`.
    fn repository(path: &Path) {
        fs::create_dir_all(path).unwrap();
        git(path, &["init", "--quiet", "--initial-branch=main"]);
    }

    fn command(&self, args: &[&str]) -> Command {
        self.prepared(Command::new(env!("CARGO_BIN_EXE_mxv")).args(args))
    }

    /// Returns `command` with the directory and the variables of each run.
    fn prepared(&self, command: Command) -> Command {
        let at = |name: &str| self.root().join(name);
        let mut command = command
            .current_dir(self.here())
            .env_clear()
            .env("PATH", PATH)
            .env("HOME", at("home"))
            .env("MXV_ROOT", at("mxv"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_STATE_HOME", at("state"));
        for (name, value) in GIT_ENV {
            command = command.env(name, value);
        }
        let origins = at("origins").display().to_string();
        command
            .env("GIT_CONFIG_COUNT", "2")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("url.file://{origins}/.insteadOf"),
            )
            .env("GIT_CONFIG_VALUE_0", "ssh://git@github.com/")
            .env(
                "GIT_CONFIG_KEY_1",
                format!("url.file://{origins}/.insteadOf"),
            )
            .env("GIT_CONFIG_VALUE_1", "https://github.com/")
            // An address that no setting rewrites reaches no server.
            .env("GIT_SSH_COMMAND", "false")
    }

    fn ran(&self, args: &[&str]) -> Ran {
        Self::finished(self.command(args))
    }

    fn finished(command: Command) -> Ran {
        let output = command.output().unwrap();
        Ran {
            exit: output.status.code().unwrap(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn done(&self, args: &[&str]) {
        let ran = self.ran(args);
        assert_eq!(ran.exit, 0, "{args:?}: {}", ran.stderr);
    }

    /// Returns the failure document of `args`.
    fn document(&self, args: &[&str]) -> Value {
        let ran = self.ran(&[args, &["--json"]].concat());
        serde_json::from_str(&ran.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {}", ran.stderr))
    }

    /// Checks that `args` are refused with the steps `helps`.
    fn helps(&self, args: &[&str], helps: &[&str]) {
        let ran = self.ran(args);
        assert_ne!(ran.exit, 0, "{args:?}");
        assert_eq!(ran.helps(), helps, "{args:?}: {}", ran.stderr);
    }

    /// Checks that the first step of the refusal of `mxv new` with `args` is
    /// `mxv new` with `step`.
    fn first(&self, args: &[&str], step: &str) {
        let args = [&["new"], args].concat();
        self.helps(&args, &[&format!("run `mxv new {step}`"), NEW_HELP]);
    }

    /// Checks that the refusal of `args` has only the step that shows the
    /// help of the command.
    fn unchanged(&self, args: &[&str]) {
        self.helps(args, &[&format!("run `mxv {} -h`", args[0])]);
    }

    /// Runs the command of the step `help` in a shell, as a caller who copies
    /// it does.
    fn follow(&self, help: &str) -> Ran {
        let line = help.strip_prefix("run `").unwrap();
        let line = line.strip_suffix('`').unwrap();
        let programs = Path::new(env!("CARGO_BIN_EXE_mxv")).parent().unwrap();
        let path = format!("{}:{PATH}", programs.display());
        let shell = Command::new("/bin/sh").args(["-c", line]);
        Self::finished(self.prepared(shell).env("PATH", path))
    }
}

/// Returns a step that runs `call`, as a failure document holds it.
fn run(call: &str) -> Value {
    json!({ "kind": "run", "call": call })
}

#[test]
fn a_repository_after_the_name_without_no_sweep_is_refused_with_the_command_that_works() {
    let setup = Setup::fetched(&["acme/widget"]);
    let args = ["new", "fix-login", "widget"];
    let ran = setup.ran(&args);
    assert_eq!(ran.exit, 2);
    assert_eq!(
        ran.stderr,
        "error: unexpected argument 'widget' found\n  \
         usage: mxv new [OPTIONS] <NAME> [REPO]...\n  \
         help:  run `mxv new fix-login --repo github.com/acme/widget --no-sweep`\n  \
         help:  run `mxv new -h`\n  \
         code:  mxv::cli::usage\n"
    );
    assert_eq!(
        setup.document(&args),
        json!({
            "schema": "mxv/failure/v1",
            "code": "mxv::cli::usage",
            "message": "unexpected argument 'widget' found",
            "fields": { "argument": "widget" },
            "recovery": run("mxv new fix-login --repo github.com/acme/widget --no-sweep"),
            "alternatives": [run("mxv new -h")],
        })
    );
    let followed = setup.follow(ran.helps()[0]);
    assert_eq!(followed.exit, 0, "{}", followed.stderr);
}

#[test]
fn the_step_keeps_each_flag_of_the_caller_beside_the_repository_that_it_belongs_to() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    let widget = "fix-login --repo github.com/acme/widget";
    let both = "fix-login --repo github.com/acme/widget --repo github.com/acme/gadget";
    for (args, step) in [
        (&["fix-login", "widget"][..], format!("{widget} --no-sweep")),
        (&["fix-login", "widget", "gadget"], format!("{both} --no-sweep")),
        (&["fix-login", "widget,gadget"], format!("{both} --no-sweep")),
        (
            &["fix-login", "widget", "--branch", "topic"],
            format!("{widget} --branch topic --no-sweep"),
        ),
        (
            &["fix-login", "--branch", "topic", "widget"],
            format!("{widget} --branch topic --no-sweep"),
        ),
        (
            &["--branch=topic", "fix-login", "widget"],
            format!("{widget} --branch topic --no-sweep"),
        ),
        (
            &["fix-login", "widget", "--pr", "12"],
            format!("{widget} --pr 12 --no-sweep"),
        ),
        (
            &["fix-login", "widget", "gadget", "--branch", "topic"],
            format!("{both} --branch topic --no-sweep"),
        ),
        (
            &["fix-login", "widget", "--as", "one", "gadget", "--branch", "topic"],
            "fix-login --repo github.com/acme/widget --as one --repo github.com/acme/gadget --branch topic --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "widget", "--no-clone", "--manifest", "next file.toml"],
            format!("{widget} --manifest 'next file.toml' --no-clone --no-sweep"),
        ),
        (
            &["fix-login", "https://github.com/acme/widget"],
            "fix-login --repo https://github.com/acme/widget --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "github.com/acme/other"],
            "fix-login --repo github.com/acme/other --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "nothing", "--no-sweep"],
            "fix-login --repo <PATH|ORIGIN> --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "widget", "nothing", "--no-sweep"],
            format!("{widget} --repo <PATH|ORIGIN> --no-sweep"),
        ),
        (
            &["fix-login", "widget", "nothing", "--dry-run"],
            format!("{widget} --repo <PATH|ORIGIN> --dry-run"),
        ),
        // Only a whole last part is the name of an origin.
        (
            &["fix-login", "widge"],
            "fix-login --repo <PATH|ORIGIN> --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "Widget"],
            "fix-login --repo <PATH|ORIGIN> --no-sweep".to_owned(),
        ),
        (
            &["fix-login", "acme/widget"],
            "fix-login --repo <PATH|ORIGIN> --no-sweep".to_owned(),
        ),
    ] {
        setup.first(args, &step);
    }
}

#[test]
fn each_whole_step_runs_without_the_refusal_that_printed_it() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    for (name, args) in [
        ("one", &["widget"][..]),
        ("two", &["widget,gadget"]),
        ("three", &["--branch", "topic", "widget"]),
        ("four", &["--repo", "widget", "--no-sweep"]),
        (
            "five",
            &["--repo", "widget", "--repo", "gadget", "--branch", "topic"],
        ),
    ] {
        let refused = setup.ran(&[&["new", name], args].concat());
        assert_ne!(refused.exit, 0, "{args:?}");
        let followed = setup.follow(refused.helps()[0]);
        assert_eq!(followed.exit, 0, "{args:?}: {}", followed.stderr);
    }
}

#[test]
fn a_directory_in_a_repository_comes_before_an_origin_of_the_same_name() {
    let setup = Setup::fetched(&["acme/widget"]);
    let here = setup.here();
    fs::create_dir(here.join("widget")).unwrap();
    let origin = "fix-login --repo github.com/acme/widget --no-sweep";
    // A directory outside every repository is no repository.
    setup.first(&["fix-login", "widget"], origin);
    Setup::repository(&here.join("widget"));
    setup.first(
        &["fix-login", "widget"],
        "fix-login --repo widget --no-sweep",
    );
    let path = here.join("widget").display().to_string();
    setup.first(
        &["fix-login", &path],
        &format!("fix-login --repo {path} --no-sweep"),
    );
    Setup::repository(&here.join("my repo"));
    setup.first(
        &["fix-login", "my repo"],
        "fix-login --repo 'my repo' --no-sweep",
    );
    Setup::repository(&here.join("jane's"));
    setup.first(
        &["fix-login", "jane's"],
        r"fix-login --repo 'jane'\''s' --no-sweep",
    );
}

#[test]
fn several_fetched_origins_of_the_name_give_the_caller_the_choice() {
    let setup = Setup::fetched(&["example/widget", "acme/widget", "acme/gadget"]);
    let choose =
        "choose the repository that you mean, because mxv has fetched 2 origins named \"widget\"";
    let acme = "mxv new fix-login --repo github.com/acme/widget --no-sweep";
    let example = "mxv new fix-login --repo github.com/example/widget --no-sweep";
    let args = ["new", "fix-login", "widget", "--no-sweep"];
    setup.helps(
        &args,
        &[
            choose,
            NEW_HELP,
            &format!("run `{acme}`"),
            &format!("run `{example}`"),
        ],
    );
    let document = setup.document(&args);
    assert_eq!(
        document["recovery"],
        json!({ "kind": "hint", "text": choose })
    );
    assert_eq!(
        document["alternatives"],
        json!([run("mxv new -h"), run(acme), run(example)])
    );
    // One of several words leaves its place to the caller.
    setup.first(
        &["fix-login", "widget", "gadget"],
        "fix-login --repo <PATH|ORIGIN> --repo github.com/acme/gadget --no-sweep",
    );
    // The refusal of the value of `--repo` gives the same choice.
    let args = ["new", "fix-login", "--repo", "widget", "--no-sweep"];
    setup.helps(
        &args,
        &[
            choose,
            &format!("run `{acme}`"),
            &format!("run `{example}`"),
        ],
    );
}

#[test]
fn more_than_five_origins_of_the_name_print_the_first_five() {
    let owners = ["a", "b", "c", "d", "e", "f"];
    let setup = Setup::fetched(
        &owners
            .map(|owner| format!("{owner}/widget"))
            .each_ref()
            .map(String::as_str),
    );
    let ran = setup.ran(&["new", "fix-login", "widget"]);
    let helps = ran.helps();
    assert_eq!(
        helps[0],
        "choose the repository that you mean, because mxv has fetched 6 origins named \"widget\"; the first 5 are below"
    );
    assert_eq!(helps.len(), 7, "{helps:?}");
    assert!(helps[6].contains("github.com/e/widget"), "{helps:?}");
}

#[test]
fn an_origin_that_no_fetch_finished_or_that_no_person_named_is_not_offered() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    fs::remove_file(setup.mirror("acme/widget").join("FETCH_HEAD")).unwrap();
    git(
        &setup.mirror("acme/gadget"),
        &["config", "--unset-all", "mxv.origin"],
    );
    for word in ["widget", "gadget"] {
        setup.first(
            &["fix-login", word],
            "fix-login --repo <PATH|ORIGIN> --no-sweep",
        );
    }
}

#[test]
fn a_word_that_no_command_line_prints_is_left_to_the_caller() {
    let setup = Setup::fetched(&["acme/widget"]);
    for word in ["a\u{202e}b", "a\nb", "a`b"] {
        Setup::repository(&setup.here().join(word));
        setup.first(
            &["fix-login", word],
            "fix-login --repo <PATH|ORIGIN> --no-sweep",
        );
        for flag in ["--branch", "--as", "--manifest"] {
            setup.unchanged(&["new", "fix-login", "widget", flag, word]);
        }
    }
}

#[test]
fn a_line_that_may_mean_something_else_keeps_its_refusal() {
    let setup = Setup::fetched(&["acme/widget"]);
    for args in [
        &["new", "fix-login", "-widget"][..],
        &["new", "fix-login", "--", "widget"],
        &["new", "fix-login", "--repo", "widget", "gadget"],
        &["new", "fix-login", "--from", "widget", "gadget"],
        &[
            "new",
            "fix-login",
            "gadget",
            "--repo",
            "widget",
            "--no-sweep",
        ],
        &[
            "new",
            "fix-login",
            "gadget",
            "--from",
            "widget",
            "--no-sweep",
        ],
        &["new", "my/login", "widget"],
        &["new", "fix-login", "widget", "--unknown"],
    ] {
        setup.unchanged(args);
    }
}

#[test]
fn a_step_repeats_no_credential() {
    let setup = Setup::fetched(&["acme/widget"]);
    for word in [
        "https://user:hunter2@github.com/acme/widget",
        "user:hunter2@github.com/acme/widget",
        "https://github.com/acme/widget?token=hunter2",
    ] {
        setup.unchanged(&["new", "fix-login", word]);
        setup.unchanged(&["new", "fix-login", "widget", word]);
        setup.unchanged(&["new", "fix-login", word, "--no-sweep"]);
        setup.unchanged(&["new", "fix-login", "widget", word, "--no-sweep"]);
    }
}

#[test]
fn a_lookup_that_fails_leaves_the_refusal_as_it_was() {
    let setup = Setup::fetched(&["acme/widget"]);
    let owners = setup.root().join("data/mxv/mirrors/github.com");
    let mode = |bits| fs::set_permissions(&owners, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o000);
    let readable = fs::read_dir(&owners).is_ok();
    let usage = setup.ran(&["new", "fix-login", "widget", "--no-sweep"]);
    let value = setup.ran(&["new", "fix-login", "--repo", "widget", "--no-sweep"]);
    mode(0o755);
    // A test that runs as root reads the directory in any case.
    if !readable {
        assert_eq!(usage.helps(), [NEW_HELP]);
        assert_eq!(value.helps(), [PASS_A_PATH]);
    }
}

#[test]
fn the_lookup_waits_for_no_lock_and_contacts_no_origin() {
    let setup = Setup::fetched(&["acme/widget"]);
    let _workspace = held_lock::hold(&setup.root().join("state/mxv"), "triage");
    fs::remove_dir_all(setup.root().join("origins")).unwrap();
    let started = Instant::now();
    setup.first(
        &["fix-login", "widget"],
        "fix-login --repo github.com/acme/widget --no-sweep",
    );
    // mxv waits five seconds for a lock.
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_repo_value_that_names_a_fetched_origin_is_refused_with_its_short_form() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    let args = ["new", "fix-login", "--repo", "widget", "--no-sweep"];
    let ran = setup.ran(&args);
    assert_eq!(ran.exit, 1);
    assert_eq!(
        ran.stderr,
        "error: \"widget\" is not a git repository with a working tree\n  \
         help:  run `mxv new fix-login --repo github.com/acme/widget --no-sweep`\n  \
         code:  mxv::repository::not_found\n"
    );
    assert_eq!(
        setup.document(&args),
        json!({
            "schema": "mxv/failure/v1",
            "code": "mxv::repository::not_found",
            "message": "\"widget\" is not a git repository with a working tree",
            "fields": { "path": "widget" },
            "recovery": run("mxv new fix-login --repo github.com/acme/widget --no-sweep"),
        })
    );
    let widget = "--repo github.com/acme/widget";
    for (args, step) in [
        (
            &["new", "--repo", "widget", "fix-login"][..],
            format!("mxv new fix-login {widget} --no-sweep"),
        ),
        (
            &["new", "fix-login", "--repo", "widget", "--dry-run"],
            format!("mxv new fix-login {widget} --dry-run"),
        ),
        (
            &[
                "new",
                "fix-login",
                "--repo",
                "widget",
                "--as",
                "w",
                "--repo",
                "gadget",
                "--branch",
                "topic",
            ],
            format!(
                "mxv new fix-login {widget} --as w --repo github.com/acme/gadget --branch topic --no-sweep"
            ),
        ),
        (
            &["new", "fix-login", "--repo", "widget", "--repo", "nothing"],
            format!("mxv new fix-login {widget} --repo <PATH|ORIGIN> --no-sweep"),
        ),
        (
            &["add", "-w", "triage", "--repo", "widget"],
            format!("mxv add --workspace triage {widget}"),
        ),
        (
            &[
                "add",
                "-w",
                "triage",
                "--repo",
                "widget",
                "--as",
                "w",
                "--branch",
                "topic",
                "--no-clone",
                "--dry-run",
            ],
            format!(
                "mxv add --workspace triage {widget} --as w --branch topic --no-clone --dry-run"
            ),
        ),
    ] {
        setup.helps(args, &[&format!("run `{step}`")]);
    }
}

#[test]
fn a_repo_value_that_names_nothing_says_what_repo_takes() {
    let setup = Setup::fetched(&["acme/widget"]);
    let none = format!(
        "{PASS_A_PATH}, or an origin such as github.com/<OWNER>/<NAME>; mxv has fetched no origin named \"nothing\" whose address you gave it"
    );
    for args in [
        &["new", "fix-login", "--repo", "nothing", "--no-sweep"][..],
        &["add", "-w", "triage", "--repo", "nothing"],
    ] {
        setup.helps(args, &[&none]);
    }
    for args in [
        &["new", "fix-login", "--repo", "./widget", "--no-sweep"][..],
        &["new", "fix-login", "--repo", "acme/widget", "--no-sweep"],
        &["new", "fix-login", "--from", "widget", "--no-sweep"],
        &["add", "-w", "triage", "--repo", "src/widget"],
    ] {
        setup.helps(args, &[PASS_A_PATH]);
    }
}

#[test]
fn status_and_archive_take_the_workspace_as_a_word() {
    let setup = Setup::fetched(&["acme/widget"]);
    for args in [
        &["status", "triage"][..],
        &["status", "--json", "triage"],
        &["--no-input", "status", "triage"],
        &["archive", "triage", "--dry-run"],
        &["archive", "--dry-run", "--force", "triage"],
    ] {
        setup.done(args);
    }
    assert!(setup.root().join("mxv/triage").is_dir());
    setup.done(&["archive", "triage"]);
    assert!(!setup.root().join("mxv/triage").exists());
}

#[test]
fn a_word_that_is_no_workspace_or_stands_beside_the_flag_is_refused_and_archives_nothing() {
    let setup = Setup::fetched(&["acme/widget"]);
    for args in [
        &["status", "-w", "triage", "web"][..],
        &["status", "--workspace=web", "triage"],
        &["status", "triage", "web"],
        &["archive", "triage", "-w", "web", "--yes"],
        &["archive", "triage", "-w", "triage"],
        &["archive", "triage", "web"],
        // These verbs keep their refusal.
        &["preflight", "triage"],
        &["pin", "triage"],
        &["unpin", "triage"],
    ] {
        assert_eq!(setup.ran(args).exit, 2, "{args:?}");
        setup.unchanged(args);
    }
    for (args, code) in [
        (&["status", "nothing"][..], "mxv::workspace::not_found"),
        (&["status", "../triage"], "mxv::workspace::bad_name"),
        (&["archive", "nothing", "--yes"], "mxv::archive::not_found"),
        (&["archive", "../triage"], "mxv::workspace::bad_name"),
    ] {
        assert_eq!(setup.document(args)["code"], code, "{args:?}");
    }
    // The status of the proxy is another command.
    setup.helps(
        &["proxy", "status", "triage"],
        &["run `mxv proxy status -h`"],
    );
    assert!(setup.root().join("mxv/triage").is_dir());
}

impl Setup {
    /// Runs `mxv new` with `args` and `--no-sweep`, and returns the row.
    fn made(&self, args: &[&str]) -> Value {
        let document = self.document(&[&["new"], args, &["--no-sweep"]].concat());
        assert!(document["code"].is_null(), "{args:?}: {document}");
        document["data"].clone()
    }

    /// Returns the branch and the origin of the checkout `path`, below the
    /// root of the workspaces.
    fn checkout(&self, path: &str) -> (String, String) {
        let at = self.root().join("mxv").join(path);
        let read = |args: &[&str]| git(&at, args).trim().to_owned();
        (
            read(&["branch", "--show-current"]),
            read(&["config", "remote.origin.url"]),
        )
    }
}

#[test]
fn a_word_that_names_one_repository_makes_the_workspace_and_the_result_names_its_origin() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    let row = setup.made(&["one", "widget"]);
    assert_eq!(row["origins"], json!(["widget: github.com/acme/widget"]));
    let (branch, origin) = setup.checkout("one/widget");
    assert_eq!(branch, "one");
    assert!(origin.contains("acme/widget"), "{origin}");

    let ran = setup.ran(&["new", "two", "widget", "gadget", "--no-sweep"]);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    for name in ["widget", "gadget"] {
        let shown = format!("{name}: github.com/acme/{name}");
        assert!(ran.stdout.contains(&shown), "{}", ran.stdout);
        let note = format!("note: the checkout \"{name}\" is of \"github.com/acme/{name}\"\n");
        assert!(ran.stderr.contains(&note), "{}", ran.stderr);
        assert!(setup.root().join("mxv/two").join(name).is_dir());
    }

    // The word is the origin, so there is nothing to name.
    let row = setup.made(&["three", "github.com/acme/widget"]);
    assert_eq!(row["origins"], Value::Null);
    let origin = setup.root().join("origins/acme/widget.git");
    let origin = origin.display().to_string();
    git(&setup.here(), &["clone", "--quiet", &origin, "gadget"]);
    let row = setup.made(&["four", "gadget"]);
    // The directory comes before the mirror of that name, and the result names
    // the repository that it is.
    assert_eq!(row["origins"], json!([format!("gadget: {origin}")]));
    let (_, origin) = setup.checkout("four/gadget");
    assert!(origin.contains("acme/widget"), "{origin}");
}

#[test]
fn a_directory_in_a_repository_names_the_repository_around_it() {
    let setup = Setup::fetched(&["acme/widget", "acme/docs"]);
    let origin = setup.root().join("origins/acme/widget.git");
    let origin = origin.display().to_string();
    let here = setup.here();
    git(
        &setup.root(),
        &["clone", "--quiet", &origin, here.to_str().unwrap()],
    );
    fs::create_dir(here.join("docs")).unwrap();
    let ran = setup.ran(&["new", "one", "docs", "--no-sweep"]);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    let note = format!("note: the checkout \"here\" is of {origin:?}\n");
    assert!(ran.stderr.contains(&note), "{}", ran.stderr);
}

#[test]
fn a_flag_applies_to_a_lone_word_anywhere_and_otherwise_to_the_word_before_it() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    setup.made(&["--branch", "topic", "one", "widget"]);
    assert_eq!(setup.checkout("one/widget").0, "topic");
    setup.made(&["two", "widget", "--branch", "topic", "--as", "app"]);
    assert_eq!(setup.checkout("two/app").0, "topic");
    setup.made(&[
        "three", "widget", "--as", "app", "gadget", "--branch", "topic",
    ]);
    assert_eq!(setup.checkout("three/app").0, "three");
    assert_eq!(setup.checkout("three/gadget").0, "topic");
    let row = setup.made(&["four", "widget,gadget", "--as", "last"]);
    assert_eq!(
        row["origins"],
        json!([
            "widget: github.com/acme/widget",
            "last: github.com/acme/gadget"
        ])
    );
}

#[test]
fn a_dry_run_with_a_word_names_the_origin_and_makes_nothing() {
    let setup = Setup::fetched(&["acme/widget"]);
    let document = setup.document(&["new", "one", "widget", "--dry-run"]);
    assert_eq!(
        document["data"]["origins"],
        json!(["widget: github.com/acme/widget"]),
        "{document}"
    );
    assert!(!setup.root().join("mxv/one").exists());
}

#[test]
fn each_example_of_new_names_a_repository_that_every_directory_reaches() {
    let setup = Setup::new();
    let leaves = TOOL.get_help().get_leaves().iter();
    let new = leaves.filter(|leaf| leaf.path() == ["new"]);
    let examples: Vec<Vec<&str>> = new
        .flat_map(|leaf| leaf.get_examples())
        .map(|example| example.words().to_vec())
        .collect();
    assert!(!examples.is_empty());
    for words in &examples {
        for (at, _) in words
            .iter()
            .enumerate()
            .filter(|(_, word)| **word == "--repo")
        {
            for value in words[at + 1].split(',') {
                let short = value.strip_prefix("github.com/").unwrap_or_else(|| {
                    panic!("{words:?} names {value}, which only a directory beside it is")
                });
                if !setup.root().join(format!("origins/{short}.git")).exists() {
                    setup.origin(short);
                }
            }
        }
        setup.done(&[&["new"], words.as_slice()].concat());
    }
}

#[test]
fn a_step_with_a_quoted_path_runs_in_a_shell() {
    let setup = Setup::fetched(&["acme/widget"]);
    let origin = setup.root().join("origins/acme/widget.git");
    let origin = origin.display().to_string();
    for (name, folder) in [("one", "my repo"), ("two", "jane's"), ("three", "$(false)")] {
        git(&setup.here(), &["clone", "--quiet", &origin, folder]);
        let refused = setup.ran(&["new", name, folder, "--as", "app"]);
        let followed = setup.follow(refused.helps()[0]);
        assert_eq!(followed.exit, 0, "{folder}: {}", followed.stderr);
    }
}

#[test]
fn a_mirror_whose_address_cannot_be_read_leaves_the_refusal_as_it_was() {
    let setup = Setup::fetched(&["acme/widget", "zed/widget"]);
    fs::write(setup.mirror("acme/widget").join("config"), "[broken").unwrap();
    setup.unchanged(&["new", "fix-login", "widget"]);
    setup.helps(
        &["new", "fix-login", "--repo", "widget", "--no-sweep"],
        &[PASS_A_PATH],
    );
}

#[test]
fn an_origin_without_a_short_form_leaves_the_refusal_as_it_was() {
    let setup = Setup::fetched(&["acme/widget"]);
    let mirrors = setup.root().join("data/mxv/mirrors");
    let ported = mirrors.join("git.example.com%3A8443/acme");
    fs::create_dir_all(&ported).unwrap();
    // The mirror of an origin with a port, as a fetch of it leaves it.
    let copy = |name: &str| {
        let to = ported.join(format!("{name}.git"));
        let from = setup.mirror("acme/widget").display().to_string();
        git(
            &setup.root(),
            &[
                "clone",
                "--quiet",
                "--bare",
                &from,
                &to.display().to_string(),
            ],
        );
        let address = format!("https://git.example.com:8443/acme/{name}");
        git(&to, &["config", "mxv.origin", &address]);
        fs::write(to.join("FETCH_HEAD"), "").unwrap();
    };
    copy("widget");
    copy("ported");
    for word in ["widget", "ported"] {
        setup.unchanged(&["new", "fix-login", word]);
        setup.helps(
            &["new", "fix-login", "--repo", word, "--no-sweep"],
            &[PASS_A_PATH],
        );
    }
}

#[test]
fn a_value_with_a_comma_is_left_to_the_caller_because_repo_splits_it() {
    let setup = Setup::fetched(&["acme/widget"]);
    let owner = setup.mirror("a%2Cb/thing");
    fs::create_dir_all(owner.parent().unwrap()).unwrap();
    fs::rename(setup.mirror("acme/widget"), &owner).unwrap();
    git(
        &owner,
        &["config", "mxv.origin", "https://github.com/a,b/thing"],
    );
    setup.first(
        &["fix-login", "thing"],
        "fix-login --repo <PATH|ORIGIN> --no-sweep",
    );
}

#[test]
fn a_branch_before_a_comma_list_gets_no_step_like_one_before_several_words() {
    let setup = Setup::fetched(&["acme/widget", "acme/gadget"]);
    for words in [&["widget,gadget"][..], &["widget", "gadget"]] {
        let args = [&["new", "fix-login", "--branch", "topic"], words].concat();
        setup.unchanged(&args);
    }
}

#[test]
fn the_help_of_no_sweep_is_true_for_a_dry_run() {
    let setup = Setup::new();
    let page = setup.ran(&["new", "-h"]).stdout;
    let line = page.lines().find(|line| line.contains("--no-sweep"));
    assert!(line.unwrap().contains("Without it, a real run "), "{page}");
    let page = setup.ran(&["new", "--help"]).stdout;
    assert!(page.contains("a dry run only names them"), "{page}");
}
