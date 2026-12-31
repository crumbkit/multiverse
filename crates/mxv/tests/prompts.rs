//! The test of CLI-12 in the Rust standards: every prompt has a flag that
//! answers it, and a command that would prompt fails, without a terminal
//! or with `--no-input`, with a code that names the flag.
//!
//! [`ANSWERED`] lists each command that takes `--yes`, with the state that
//! makes it ask, and [`every_command_with_yes_is_listed`] checks the list
//! against the command tree, so a new command with `--yes` fails here
//! until it gets a row. One test runs every row twice: with its standard
//! input from a pipe, as a script or an agent runs it, and with
//! `--no-input` at a pseudo-terminal that the `script` program opens. Both
//! runs must fail with `mxv::confirmation::needs_yes`, name `--yes` in the
//! recovery and change nothing.
//!
//! The comparison with the command tree finds only the prompts that `--yes`
//! answers. Two questions have no flag that answers them, because only a
//! person may answer them, so this file lists them by hand: the grant of
//! wider permissions that `up`, `restart` and `grant` ask for, and the
//! trust of the proxy's certificate authority, which also raises the system's password
//! prompt. Their tests expect each to fail with its own code and a
//! recovery that a person runs at a terminal. A new prompt without `--yes`
//! needs a test here that the tree comparison does not ask for. `mxv preflight` asks only at a terminal and never fails for
//! want of an answer, so it has no test of its refusal here.
//!
//! A coding agent can run mxv at a pseudo-terminal and type an answer, so
//! the tests at the end run `up`, `grant`, `proxy trust` and `preflight` at
//! a terminal with `AGENT=claude-code` and `y` typed. mxv must ask nothing
//! and approve nothing, as it does from a pipe.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
#[expect(
    dead_code,
    reason = "the tests grant every workspace through grant_all, never through before"
)]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
mod terminal;

use std::collections::BTreeSet;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use clap::CommandFactory as _;
use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};
use crate::terminal::{document, script, script_args};

/// How long a run may take before the test fails, so a command that blocks
/// on a question fails the test that runs it instead of the whole job.
const DEADLINE: Duration = Duration::from_secs(60);

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write in a checkout"
    )]
    fs::write(path, text).unwrap();
}

/// A temporary directory with a repository `app` and a workspace `triage`
/// of it.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repository(&setup.root());
        let (exit, document) = setup.piped(&["new", "triage", "--repo", "app", "--no-sweep"]);
        assert_eq!(exit, 0, "{document}");
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    fn checkout(&self) -> PathBuf {
        self.workspace().join("app")
    }

    fn archive_record(&self) -> PathBuf {
        self.root().join("state/mxv/archives/triage/archive.json")
    }

    /// Returns `command` with only the variables of a run: the workspace
    /// root, the XDG directories and git without the person's
    /// configuration.
    fn with_variables(&self, command: Command) -> Command {
        command
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables())
    }

    /// Returns the variables of a run: the workspace root, the XDG
    /// directories and git without the person's configuration.
    fn variables(&self) -> Vec<(String, String)> {
        let root = self.root();
        let at = |name: &str| root.join(name).display().to_string();
        let mut variables = vec![
            ("HOME".to_owned(), at("home")),
            ("PATH".to_owned(), PATH.to_owned()),
            ("MXV_ROOT".to_owned(), at("mxv")),
            ("XDG_CONFIG_HOME".to_owned(), at("config")),
            ("XDG_STATE_HOME".to_owned(), at("state")),
            ("XDG_DATA_HOME".to_owned(), at("data")),
            ("XDG_CACHE_HOME".to_owned(), at("cache")),
        ];
        for (name, value) in GIT_ENV {
            variables.push(((*name).to_owned(), (*value).to_owned()));
        }
        variables
    }

    /// Runs `mxv` with `args` and `--json`, with standard input from a
    /// pipe, and returns the exit code and the document that it printed.
    fn piped(&self, args: &[&str]) -> (i32, Value) {
        let output = self
            .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
            .args(args)
            .arg("--json")
            .timeout(DEADLINE)
            .output()
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?}: {error}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args`, `--no-input` and `--json` at a
    /// pseudo-terminal that the `script` program opens, so standard input
    /// and standard error are both terminals, and returns the exit code and
    /// the document that it printed.
    fn at_terminal(&self, args: &[&str]) -> (i32, Value) {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        words.extend(["--no-input".to_owned(), "--json".to_owned()]);
        let output = self
            .with_variables(script(&words))
            .timeout(DEADLINE)
            .output()
            .unwrap_or_else(|error| panic!("{args:?} at a terminal: {error}"));
        let text = String::from_utf8_lossy(&output.stdout);
        let document = document(&format!("{args:?}"), &text);
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args` and `--json` at a pseudo-terminal that the
    /// `script` program opens, with the variable `AGENT` that a coding agent
    /// sets when `agent` names one, and types `y` when a question appears.
    /// Returns the exit code and what the terminal showed.
    fn typed_yes(&self, args: &[&str], agent: Option<&str>) -> (i32, String) {
        self.typed("y", args, agent)
    }

    /// Runs `mxv` with `args` as [`Setup::typed_yes`] does for a person,
    /// types `n` at the question and returns what the terminal showed up to
    /// the question's end. The JSON document comes after it.
    fn question(&self, args: &[&str]) -> String {
        let (_, shown) = self.typed("n", args, None);
        let Some((question, _)) = shown.split_once("[y/N] ") else {
            panic!("{args:?} asked nothing: {shown:?}");
        };
        question.replace("\r\n", "\n")
    }

    /// Runs `mxv` with `args` as [`Setup::typed_yes`] does, and types
    /// `answer` at each question.
    fn typed(&self, answer: &str, args: &[&str], agent: Option<&str>) -> (i32, String) {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        words.push("--json".to_owned());
        let mut variables = self.variables();
        if let Some(agent) = agent {
            variables.push(("AGENT".to_owned(), agent.to_owned()));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the test types at the terminal while mxv runs, which the snapshot harness cannot do"
        )]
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
                writeln!(stdin, "{answer}").unwrap();
            }
        }
        drop(stdin);
        let status = child.wait().unwrap();
        (
            status.code().unwrap(),
            String::from_utf8_lossy(&shown).into_owned(),
        )
    }

    /// Returns the grant files that mxv's state directory holds.
    fn grant_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.root().join("state/mxv/phase/grants")) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect()
    }

    /// Writes an `mxv.toml` with one host unit into the checkout, which
    /// asks for permissions that no person granted.
    fn with_ungranted_unit(&self) {
        write(
            &self.checkout().join("mxv.toml"),
            "[processes.idle]\nargv = [\"sleep\", \"60\"]\n",
        );
    }
}

/// A command that asks before it changes anything and that `--yes`
/// answers.
struct Answered {
    /// The command's path in the command tree, such as `remove`.
    command: &'static str,
    /// The words that run it, after `mxv`.
    args: &'static [&'static str],
    /// Puts the setup into the state that makes the command ask.
    prepare: fn(&Setup),
    /// Returns the path that the command would delete or change if it went
    /// on, which must still exist afterwards.
    kept: fn(&Setup) -> PathBuf,
}

/// Archives the workspace `triage`.
fn archived(setup: &Setup) {
    let (exit, document) = setup.piped(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
}

/// Installs a hook in the clone, which a restore does not bring back, so an
/// archive has a warning to ask about.
fn with_a_hook(setup: &Setup) {
    let hook = setup.checkout().join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    write(&hook, "#!/bin/sh\n");
}

/// Archives the workspace `triage`, marks the archive as one that stopped
/// before it finished, and deletes its pin, which `mxv repair` moves aside.
fn retired_without_pins(setup: &Setup) {
    archived(setup);
    let path = setup.archive_record();
    let record = fs::read_to_string(&path).unwrap();
    write(
        &path,
        &record.replace("\"state\": \"archived\"", "\"state\": \"retired\""),
    );
    let record: Value = serde_json::from_str(&record).unwrap();
    let checkout = &record["checkouts"][0];
    let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
    git(
        &mirror,
        &["update-ref", "-d", checkout["pin"].as_str().unwrap()],
    );
}

/// Gives the checkout an ignored build directory, which `mxv clean`
/// deletes.
fn with_build_output(setup: &Setup) {
    write(&setup.checkout().join(".git/info/exclude"), "target/\n");
    write(&setup.checkout().join("target/debug/app"), "built");
}

/// Commits in the checkout and pushes the commit to origin's `main`, so
/// `mxv sweep` finds the workspace merged.
fn merged(setup: &Setup) {
    let checkout = setup.checkout();
    write(&checkout.join("notes.md"), "notes\n");
    git(&checkout, &["add", "notes.md"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
}

/// Leaves the run files of a name that no workspace has, which
/// `mxv repair --orphans` deletes.
fn orphaned_run_files(setup: &Setup) {
    write(&orphan(setup).join("notes"), "left behind");
}

fn orphan(setup: &Setup) -> PathBuf {
    setup.root().join("state/mxv/runs/gone")
}

fn nothing(_: &Setup) {}

/// Gives the checkout a unit and grants it, as a person's yes would, so
/// `mxv revoke` has a grant to remove.
fn granted(setup: &Setup) {
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\n",
    );
    grants::grant_all(&setup.root().join("state/mxv"));
}

/// Returns the grant file that [`granted`] wrote.
fn grant_file(setup: &Setup) -> PathBuf {
    fs::read_dir(setup.root().join("state/mxv/phase/grants"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .unwrap()
}

/// Every command that `--yes` answers, each in a state that makes it ask.
const ANSWERED: &[Answered] = &[
    Answered {
        command: "remove",
        args: &["remove", "triage"],
        prepare: nothing,
        kept: Setup::workspace,
    },
    Answered {
        command: "remove",
        args: &["remove", "--archived", "triage"],
        prepare: archived,
        kept: Setup::archive_record,
    },
    Answered {
        command: "archive",
        args: &["archive", "-w", "triage"],
        prepare: with_a_hook,
        kept: Setup::workspace,
    },
    Answered {
        command: "restore",
        args: &["restore", "triage"],
        prepare: archived,
        kept: Setup::archive_record,
    },
    Answered {
        command: "sweep",
        args: &["sweep"],
        prepare: merged,
        kept: Setup::workspace,
    },
    Answered {
        command: "clean",
        args: &["clean", "--all", "--idle", "0s"],
        prepare: with_build_output,
        kept: |setup| setup.checkout().join("target/debug/app"),
    },
    Answered {
        command: "repair",
        args: &["repair", "triage"],
        prepare: retired_without_pins,
        kept: Setup::archive_record,
    },
    Answered {
        command: "repair",
        args: &["repair", "--orphans"],
        prepare: orphaned_run_files,
        kept: orphan,
    },
    Answered {
        command: "revoke",
        args: &["revoke", "triage"],
        prepare: granted,
        kept: grant_file,
    },
];

/// Returns the path of each command below `command` that takes `--yes`,
/// with its names below the root joined by spaces, such as `repair`.
fn with_yes(command: &clap::Command, above: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for sub in command.get_subcommands() {
        let path = if above.is_empty() {
            sub.get_name().to_owned()
        } else {
            format!("{above} {}", sub.get_name())
        };
        if sub.get_arguments().any(|arg| arg.get_long() == Some("yes")) {
            found.insert(path.clone());
        }
        found.extend(with_yes(sub, &path));
    }
    found
}

#[test]
fn every_command_with_yes_is_listed() {
    let mut command = mxv::Cli::command();
    command.build();
    let listed: BTreeSet<String> = ANSWERED
        .iter()
        .map(|answered| answered.command.to_owned())
        .collect();
    assert_eq!(with_yes(&command, ""), listed);
}

#[test]
fn every_command_with_yes_asks_for_it_without_a_terminal() {
    for answered in ANSWERED {
        let args = answered.args;
        let setup = Setup::new();
        (answered.prepare)(&setup);
        let kept = (answered.kept)(&setup);
        assert!(kept.exists(), "{args:?}: {} is missing", kept.display());
        for (how, (exit, document)) in [
            ("from a pipe", setup.piped(args)),
            ("with --no-input at a terminal", setup.at_terminal(args)),
        ] {
            assert_eq!(exit, 1, "{args:?} {how}: {document}");
            assert_eq!(
                document["code"], "mxv::confirmation::needs_yes",
                "{args:?} {how}: {document}"
            );
            assert_eq!(
                document["recovery"]["kind"], "run",
                "{args:?} {how}: {document}"
            );
            let call = document["recovery"]["call"].as_str().unwrap();
            assert!(
                call.split(' ').any(|word| word == "--yes"),
                "{args:?} {how}: {document}"
            );
            assert!(kept.exists(), "{args:?} {how}: {} is gone", kept.display());
        }
    }
}

/// Expects the run of `args`, made `how`, which exited with `exit` and
/// printed `document`, to fail with `code` and a recovery that a person
/// runs at a terminal, because no flag answers the question.
fn refused_for_a_person(args: &[&str], how: &str, (exit, document): (i32, Value), code: &str) {
    assert_eq!(exit, 1, "{args:?} {how}: {document}");
    assert_eq!(document["code"], code, "{args:?} {how}: {document}");
    assert_eq!(
        document["recovery"]["then"]["kind"], "terminal",
        "{args:?} {how}: {document}"
    );
    let text = document["recovery"]["repair"].as_str().unwrap();
    assert!(text.starts_with("let a person"), "{text}");
}

#[test]
fn up_and_restart_refuse_an_ungranted_unit_without_a_terminal() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\n",
    );
    for verb in ["up", "restart"] {
        let args = [verb, "-w", "triage"];
        let code = "mxv::permissions::not_granted";
        refused_for_a_person(&args, "from a pipe", setup.piped(&args), code);
        refused_for_a_person(
            &args,
            "with --no-input at a terminal",
            setup.at_terminal(&args),
            code,
        );
    }
}

/// tests/proxy.rs runs `mxv proxy trust` from a pipe, and its real-Caddy
/// tests run `mxv proxy install` with `--no-input` at a terminal.
#[test]
fn proxy_trust_with_no_input_refuses_at_a_terminal() {
    let setup = Setup::new();
    let args = ["proxy", "trust"];
    refused_for_a_person(
        &args,
        "with --no-input at a terminal",
        setup.at_terminal(&args),
        "mxv::proxy::trust_needs_person",
    );
}

#[test]
fn grant_refuses_without_a_terminal_and_takes_no_answering_flag() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\n",
    );
    let args = ["grant", "--all"];
    let code = "mxv::permissions::not_granted";
    refused_for_a_person(&args, "from a pipe", setup.piped(&args), code);
    refused_for_a_person(
        &args,
        "with --no-input at a terminal",
        setup.at_terminal(&args),
        code,
    );
    let mut command = mxv::Cli::command();
    command.build();
    let grant = command
        .get_subcommands()
        .find(|sub| sub.get_name() == "grant")
        .unwrap();
    let flags: Vec<&str> = grant
        .get_arguments()
        .filter_map(clap::Arg::get_long)
        .collect();
    assert!(!flags.contains(&"yes"), "{flags:?}");
}

/// The variable that Claude Code sets in the shell of each command it runs.
const AGENT: Option<&str> = Some("claude-code");

/// The first words of the question of `mxv up`, which only a person sees. mxv can
/// break the line after them.
const PERMISSIONS_QUESTION: &str = "asks for access that leaves";

#[test]
fn mxv_up_run_by_an_agent_at_a_terminal_asks_nothing_and_refuses_the_wider_permissions() {
    let setup = Setup::new();
    setup.with_ungranted_unit();

    let (exit, shown) = setup.typed_yes(&["up", "-w", "triage"], AGENT);

    assert_eq!(exit, 1, "{shown}");
    assert!(!shown.contains(PERMISSIONS_QUESTION), "{shown}");
    let document = document("mxv up", &shown);
    assert_eq!(document["code"], "mxv::permissions::not_granted", "{shown}");
    assert_eq!(setup.grant_files(), Vec::<PathBuf>::new(), "{shown}");
}

#[test]
fn mxv_grant_run_by_an_agent_at_a_terminal_refuses_and_saves_no_stable_id() {
    let setup = Setup::new();
    setup.with_ungranted_unit();
    let record = setup.root().join("state/mxv/workspaces/triage.json");
    let before = fs::read_to_string(&record).unwrap();

    let (exit, shown) = setup.typed_yes(&["grant", "--all"], AGENT);

    assert_eq!(exit, 1, "{shown}");
    assert!(!shown.contains("[y/N]"), "{shown}");
    let document = document("mxv grant", &shown);
    assert_eq!(document["code"], "mxv::permissions::not_granted", "{shown}");
    assert_eq!(fs::read_to_string(&record).unwrap(), before, "{shown}");
    assert_eq!(setup.grant_files(), Vec::<PathBuf>::new(), "{shown}");
}

#[test]
fn mxv_proxy_trust_run_by_an_agent_at_a_terminal_fails_with_trust_needs_person() {
    let setup = Setup::new();
    let args = ["proxy", "trust"];

    let (exit, shown) = setup.typed_yes(&args, AGENT);

    refused_for_a_person(
        &args,
        "by an agent at a terminal",
        (exit, document("mxv proxy trust", &shown)),
        "mxv::proxy::trust_needs_person",
    );
}

#[test]
fn mxv_preflight_run_by_an_agent_at_a_terminal_approves_nothing() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[secrets.vault]\ncheck = [\"true\"]\nsign_in = \"never needed\"\n",
    );

    let (_, shown) = setup.typed_yes(&["preflight", "-w", "triage"], AGENT);

    assert!(!shown.contains("[y/N]"), "{shown}");
    let document = document("mxv preflight", &shown);
    assert_eq!(
        document["data"]["secrets"][0]["reason"], "not_approved",
        "{shown}"
    );
}

#[test]
fn mxv_up_run_by_a_person_at_a_terminal_asks_and_a_yes_writes_the_grant() {
    let setup = Setup::new();
    setup.with_ungranted_unit();

    let (_, shown) = setup.typed_yes(&["up", "-w", "triage"], None);
    let (exit, document) = setup.piped(&["down", "-w", "triage"]);

    assert!(shown.contains(PERMISSIONS_QUESTION), "{shown}");
    assert_eq!(setup.grant_files().len(), 1, "{shown}");
    assert_eq!(exit, 0, "{document}");
}

/// Returns the words of `mxv <outer> -- mxv grant triage`, which runs a
/// second mxv as the command of the first.
fn nested_grant(outer: &[&'static str]) -> Vec<&'static str> {
    let mut words = outer.to_vec();
    words.extend(["--", env!("CARGO_BIN_EXE_mxv"), "grant", "triage"]);
    words
}

/// The outer commands that run a command at mxv's terminal: `mxv exec`, and
/// the task `nested`, whose program is `env`, so it runs the words after it.
const OUTER: [&[&str]; 2] = [
    &["exec", "-w", "triage", "--no-gate"],
    &["run", "-w", "triage", "nested"],
];

/// The task that [`OUTER`] names.
const NESTED_TASK: &str = "[tasks.nested]\nargv = [\"env\"]\ngate = false\n";

/// Gives the checkout a unit that no person granted and [`NESTED_TASK`].
fn with_nested_task(setup: &Setup) {
    write(
        &setup.checkout().join("mxv.toml"),
        &format!("[processes.idle]\nargv = [\"sleep\", \"60\"]\n\n{NESTED_TASK}"),
    );
}

#[test]
fn an_mxv_inside_an_agents_mxv_exec_or_mxv_run_asks_no_question_and_writes_no_grant() {
    for outer in OUTER {
        let setup = Setup::new();
        with_nested_task(&setup);

        let (exit, shown) = setup.typed_yes(&nested_grant(outer), AGENT);

        assert!(!shown.contains("[y/N]"), "{outer:?}: {shown}");
        assert_eq!(exit, 1, "{outer:?}: {shown}");
        let document = document("the inner mxv grant", &shown);
        assert_eq!(document["code"], "mxv::permissions::not_granted", "{shown}");
        assert_eq!(
            setup.grant_files(),
            Vec::<PathBuf>::new(),
            "{outer:?}: {shown}"
        );
    }
}

#[test]
fn an_mxv_inside_a_persons_mxv_exec_or_mxv_run_still_asks_and_a_yes_writes_the_grant() {
    for outer in OUTER {
        let setup = Setup::new();
        with_nested_task(&setup);

        let (exit, shown) = setup.typed_yes(&nested_grant(outer), None);

        assert!(shown.contains("[y/N]"), "{outer:?}: {shown}");
        assert_eq!(exit, 0, "{outer:?}: {shown}");
        assert_eq!(setup.grant_files().len(), 1, "{outer:?}: {shown}");
    }
}

/// Four names that the author of a repository can give a directory, each
/// with the form that mxv shows: ESC `[2K`, which erases the terminal's
/// line, a zero-width space, U+202E, which reverses text, and a line feed,
/// which would start a line of its own in a question.
const HOSTILE: &[(&str, &str)] = &[
    ("era\u{1b}[2Kse", "era\\u{1b}[2Kse"),
    ("co\u{200b}py", "co\\u{200b}py"),
    ("re\u{202e}verse", "re\\u{202e}verse"),
    ("fe\ned", "fe\\u{a}ed"),
];

/// Declares each directory of [`HOSTILE`] disposable in the checkout's own
/// `mxv.toml`, and makes each one, ignored by git, with a file in it.
fn with_hostile_disposable(setup: &Setup) {
    let declared: Vec<String> = HOSTILE
        .iter()
        .map(|(name, _)| {
            let escaped: String = name
                .chars()
                .map(|character| format!("\\U{:08X}", u32::from(character)))
                .collect();
            format!("\"{escaped}/\"")
        })
        .collect();
    let checkout = setup.checkout();
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [{}]\n", declared.join(", ")),
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
    write(
        &checkout.join(".git/info/exclude"),
        "era*se/\nco*py/\nre*verse/\nfe*ed/\n",
    );
    for (name, _) in HOSTILE {
        write(&checkout.join(name).join("output"), "built");
    }
}

/// Fails unless `text` shows every name of [`HOSTILE`] in its escaped form,
/// and holds no control character but its line ends and no character that
/// reverses or hides text.
fn assert_escaped(text: &str) {
    for (_, shown) in HOSTILE {
        assert!(text.contains(shown), "{shown} is missing: {text:?}");
    }
    assert_plain(text);
}

/// Fails when `text` holds a control character other than a line feed, a
/// zero-width space or U+202E.
fn assert_plain(text: &str) {
    let raw = text.chars().find(|&character| {
        (character.is_control() && character != '\n')
            || matches!(character, '\u{200b}' | '\u{202e}')
    });
    assert_eq!(raw, None, "{text:?}");
}

/// Commits an `mxv.toml` in the checkout that declares the first `count`
/// folders of `one/`, `two/` and `three/` disposable, with a file in each
/// folder, which git ignores. Origin holds the commit on the workspace's
/// branch, and on `main` too when `merged` is true.
fn with_declared(setup: &Setup, count: usize, merged: bool) {
    let names = &["one/", "two/", "three/"][..count];
    let checkout = setup.checkout();
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = {names:?}\n"),
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    let refs: &[&str] = if merged {
        &["HEAD", "HEAD:main"]
    } else {
        &["HEAD"]
    };
    git(&checkout, &[&["push", "--quiet", "origin"], refs].concat());
    write(&checkout.join(".git/info/exclude"), &names.join("\n"));
    for name in names {
        write(&checkout.join(name).join("output"), "built");
    }
}

/// Returns the last line of the question of `mxv` with `args`.
fn last_line(setup: &Setup, args: &[&str]) -> String {
    let question = setup.question(args);
    question.lines().last().unwrap().trim_end().to_owned()
}

#[test]
fn the_question_of_remove_ends_with_the_name_and_the_number_of_declared_paths() {
    for (count, paths) in [
        (0, ""),
        (1, " and 1 path that only a mxv.toml declares disposable"),
        (3, " and 3 paths that only a mxv.toml declares disposable"),
    ] {
        let setup = Setup::new();
        with_declared(&setup, count, true);
        let expected = format!("A yes deletes the workspace triage{paths}. Remove it?");
        // `--force` deletes the paths too, without naming each one first.
        for flags in [&[][..], &["--force"][..]] {
            let args = [&["remove", "triage"], flags].concat();
            assert_eq!(last_line(&setup, &args), expected, "{args:?}");
        }
        assert!(setup.checkout().exists());
    }
}

#[test]
fn the_question_of_archive_ends_with_the_name_and_the_number_of_declared_paths() {
    for (count, paths) in [
        (0, ""),
        (
            1,
            " and deletes 1 path that only a mxv.toml declares disposable",
        ),
        (
            3,
            " and deletes 3 paths that only a mxv.toml declares disposable",
        ),
    ] {
        let setup = Setup::new();
        with_declared(&setup, count, true);
        with_a_hook(&setup);
        let expected = format!("A yes archives the workspace triage{paths}. Archive it?");
        for flags in [&[][..], &["--force"][..]] {
            let args = [&["archive", "-w", "triage"], flags].concat();
            assert_eq!(last_line(&setup, &args), expected, "{args:?}");
        }
        assert!(setup.checkout().exists());
    }
}

#[test]
fn the_question_of_clean_ends_with_the_name_and_the_number_of_declared_paths() {
    for (count, paths) in [
        (
            1,
            ", including 1 path that only a mxv.toml declares disposable",
        ),
        (
            3,
            ", including 3 paths that only a mxv.toml declares disposable",
        ),
    ] {
        let setup = Setup::new();
        with_declared(&setup, count, false);
        let expected = format!(
            "A yes deletes the disposable directories of the workspace triage{paths}. Delete them?"
        );
        let args = ["clean", "triage", "--idle", "0s"];
        assert_eq!(last_line(&setup, &args), expected);
    }
    let setup = Setup::new();
    with_declared(&setup, 0, false);
    write(&setup.checkout().join(".git/info/exclude"), "target/\n");
    write(&setup.checkout().join("target/output"), "built");
    assert_eq!(
        last_line(&setup, &["clean", "triage", "--idle", "0s"]),
        "A yes deletes the disposable directories of the workspace triage. Delete them?"
    );
}

#[test]
fn the_question_of_clean_counts_no_path_that_the_archive_of_a_merged_workspace_keeps() {
    let setup = Setup::new();
    with_declared(&setup, 3, true);
    let args = ["clean", "triage", "--idle", "0s"];

    let question = setup.question(&args);

    assert!(!question.contains("three/"), "{question}");
    let last = question.lines().last().unwrap();
    assert_eq!(
        last.trim_end(),
        "A yes archives the workspace triage. Archive it?"
    );
    // A yes keeps each path in the archive, as the last line says.
    let (exit, shown) = setup.typed_yes(&args, None);
    assert_eq!(exit, 0, "{shown}");
    let (exit, document) = setup.piped(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    for name in ["one", "two", "three"] {
        assert!(setup.checkout().join(name).join("output").exists());
    }
}

#[test]
fn the_question_of_remove_shows_each_path_it_deletes_without_a_raw_control_or_format_character() {
    let setup = Setup::new();
    with_hostile_disposable(&setup);

    let question = setup.question(&["remove", "triage"]);

    assert_escaped(&question);
    assert_eq!(question.lines().count(), 2, "{question:?}");
    assert!(setup.checkout().join(HOSTILE[0].0).exists());
}

/// The headings of the question of an archive that has a warning and stops no
/// unit.
const HEADINGS: [&str; 3] = [
    "Deletes for good",
    "Warnings",
    "Keeps, and `mxv restore triage` puts back",
];

/// Returns each heading of `question`: each line that is not indented, but for
/// the first and the last, which ask.
fn headings(question: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = question
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with("  "))
        .collect();
    lines.pop();
    lines.split_off(1)
}

#[test]
fn the_question_of_archive_shows_each_path_it_deletes_without_a_raw_control_or_format_character() {
    let setup = Setup::new();
    with_hostile_disposable(&setup);

    let question = setup.question(&["archive", "-w", "triage"]);

    assert_escaped(&question);
    assert_eq!(headings(&question), HEADINGS, "{question:?}");
    assert!(setup.checkout().join(HOSTILE[0].0).exists());
}

#[test]
fn the_question_of_archive_with_force_shows_what_it_loses_and_its_warnings_escaped() {
    let setup = Setup::new();
    with_hostile_disposable(&setup);
    let exclude = setup.checkout().join(".git/info/exclude");
    let rules = fs::read_to_string(&exclude).unwrap();
    write(&exclude, &format!("{rules}no\u{200b}tes\u{1b}[2K\n"));

    let question = setup.question(&["archive", "-w", "triage", "--force"]);

    let deletes = question
        .lines()
        .find(|line| line.ends_with(", which only the repository's mxv.toml declares disposable"))
        .unwrap();
    assert_escaped(deletes);
    assert!(
        question.contains("no\\u{200b}tes\\u{1b}[2K"),
        "{question:?}"
    );
    assert_eq!(headings(&question), HEADINGS, "{question:?}");
}

/// Makes a repository in the checkout's folder `nested`, which git does not
/// track, so no archive can keep it.
fn with_nested_repository(setup: &Setup) {
    let nested = setup.checkout().join("nested");
    write(&nested.join("notes.md"), "notes\n");
    git(&nested, &["init", "--quiet"]);
    git(&nested, &["add", "notes.md"]);
    git(&nested, &["commit", "--quiet", "-m", "Notes"]);
}

#[test]
fn the_question_of_archive_counts_a_repository_with_commits_and_one_that_git_cannot_read() {
    let setup = Setup::new();
    with_nested_repository(&setup);
    let nested = setup.checkout().join("nested");
    git(&nested, &["branch", "--move", "main"]);
    let commit = git(&nested, &["rev-parse", "HEAD"]);
    let broken = setup.checkout().join("broken");
    write(&broken.join("notes.md"), "notes\n");
    git(&broken, &["init", "--quiet"]);
    fs::rename(broken.join(".git/HEAD"), broken.join(".git/HEAD.aside")).unwrap();

    let (_, refusal) = setup.piped(&["archive", "-w", "triage"]);
    let question = setup.question(&["archive", "-w", "triage", "--force"]);

    let message = refusal["message"].as_str().unwrap();
    let held = format!(
        "\"app\": the repository \"nested/\", which git does not track, holds 1 commit that no remote of it holds: \"{} in refs/heads/main\". ",
        &commit[..12]
    );
    assert!(message.contains(&held), "{refusal}");
    let (_, group) = question.split_once("\nDeletes for good\n").unwrap();
    let (group, _) = group.split_once("\n\n").unwrap();
    for part in [
        format!(
            "app: the repository nested/, which git does not track, holds 1 commit that no remote of it holds: {} in refs/heads/main",
            &commit[..12]
        ),
        "a repository that git does not track and cannot read".to_owned(),
    ] {
        assert_eq!(group.matches(&part).count(), 1, "{question}");
        assert_eq!(question.matches(&part).count(), 1, "{question}");
    }
    assert!(
        group.ends_with("which the archive cannot keep"),
        "{question}"
    );
    assert_eq!(
        question.lines().last().unwrap().trim_end(),
        "A yes archives the workspace triage and deletes 2 things that the archive cannot keep. Archive it?",
        "{question}"
    );
}

#[test]
fn the_question_of_archive_with_force_names_each_loss_once_with_the_reason_that_is_true_for_it() {
    let declared = "which only the repository's mxv.toml declares disposable";
    let unkept = "which the archive cannot keep";
    for (paths, nested, last) in [
        (1, false, "1 path that only a mxv.toml declares disposable"),
        (0, true, "1 thing that the archive cannot keep"),
        (
            1,
            true,
            "1 thing that the archive cannot keep and 1 path that only a mxv.toml declares disposable",
        ),
    ] {
        let setup = Setup::new();
        with_declared(&setup, paths, true);
        if nested {
            with_nested_repository(&setup);
        }

        let question = setup.question(&["archive", "-w", "triage", "--force"]);

        let lines = |reason: &str| -> Vec<&str> {
            question
                .lines()
                .filter(|line| line.starts_with("  ") && line.ends_with(reason))
                .collect()
        };
        assert_eq!(lines(declared).len(), paths, "{question}");
        assert_eq!(
            question.matches("\"app: one/\"").count(),
            paths,
            "{question}"
        );
        let kept_out = lines(unkept);
        assert_eq!(kept_out.len(), usize::from(nested), "{question}");
        assert!(
            kept_out.iter().all(|line| line.contains("nested/")),
            "{question}"
        );
        assert_eq!(
            question.lines().last().unwrap().trim_end(),
            format!("A yes archives the workspace triage and deletes {last}. Archive it?"),
        );
    }
}

#[test]
fn the_question_of_clean_shows_each_path_it_deletes_without_a_raw_control_or_format_character() {
    let setup = Setup::new();
    with_hostile_disposable(&setup);
    // Nobody merged this commit, so the run deletes the directories and
    // archives nothing.
    let checkout = setup.checkout();
    write(&checkout.join("notes.md"), "notes\n");
    git(&checkout, &["add", "notes.md"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);

    let question = setup.question(&["clean", "triage", "--idle", "0s"]);

    assert_escaped(&question);
    assert_eq!(question.lines().count(), 2, "{question:?}");
    assert!(setup.checkout().join(HOSTILE[0].0).exists());
}

#[test]
fn the_question_of_remove_escapes_the_directory_of_a_process_that_works_in_the_checkout() {
    let setup = Setup::new();
    with_hostile_disposable(&setup);
    #[expect(
        clippy::disallowed_methods,
        reason = "the test keeps a process in the checkout while mxv asks, which the snapshot harness cannot do"
    )]
    let mut inside = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(setup.checkout().join(HOSTILE[3].0))
        .spawn()
        .unwrap();

    let question = setup.question(&["remove", "triage", "--force"]);
    inside.kill().unwrap();
    inside.wait().unwrap();

    let (_, inside) = question.split_once(" It is in use: ").unwrap();
    assert!(inside.contains("/app/fe\\u{a}ed"), "{question:?}");
    assert_plain(&question);
    assert_eq!(question.lines().count(), 2, "{question:?}");
}

/// A unit whose write paths hold the hostile texts that mxv.toml admits in
/// a write path, a zero-width space and U+202E.
const HOSTILE_WRITES: &str = "[processes.idle]\nargv = [\"sleep\", \"60\"]\npermissions = { write = [\"co\\u200Bpy\", \"re\\u202Everse\"] }\n";

/// Fails unless `text` shows both write paths of [`HOSTILE_WRITES`] in
/// their escaped form, and no raw character.
fn assert_writes_escaped(text: &str) {
    for shown in ["co\\u{200b}py", "re\\u{202e}verse"] {
        assert!(
            text.contains(&format!(
                "idle writes \"{shown}\", which is not a build folder"
            )),
            "{text:?}"
        );
    }
    assert_plain(text);
}

#[test]
fn the_grant_question_of_up_shows_a_write_path_without_a_raw_format_character() {
    let setup = Setup::new();
    write(&setup.checkout().join("mxv.toml"), HOSTILE_WRITES);

    assert_writes_escaped(&setup.question(&["up", "-w", "triage"]));
    assert!(setup.grant_files().is_empty());
}

#[test]
fn the_question_of_grant_all_shows_a_write_path_without_a_raw_format_character() {
    let setup = Setup::new();
    write(&setup.checkout().join("mxv.toml"), HOSTILE_WRITES);

    assert_writes_escaped(&setup.question(&["grant", "--all"]));
    assert!(setup.grant_files().is_empty());
}

#[test]
fn an_mxv_inside_mxv_exec_or_mxv_run_shows_a_person_escaped_write_paths_and_refuses_an_agent() {
    for outer in OUTER {
        let setup = Setup::new();
        write(
            &setup.checkout().join("mxv.toml"),
            &format!("{HOSTILE_WRITES}\n{NESTED_TASK}"),
        );
        let nested = nested_grant(outer);

        assert_writes_escaped(&setup.question(&nested));
        let (exit, shown) = setup.typed_yes(&nested, AGENT);

        assert!(!shown.contains("[y/N]"), "{outer:?}: {shown:?}");
        assert_eq!(exit, 1, "{outer:?}: {shown:?}");
        let document = document("the inner mxv grant", &shown);
        assert_eq!(document["code"], "mxv::permissions::not_granted");
        assert!(setup.grant_files().is_empty(), "{outer:?}: {shown:?}");
    }
}

#[test]
fn the_text_of_grant_list_shows_a_write_path_without_a_raw_format_character() {
    let setup = Setup::new();
    write(&setup.checkout().join("mxv.toml"), HOSTILE_WRITES);

    let listed = setup
        .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
        .args(["grant", "--list"])
        .timeout(DEADLINE)
        .output()
        .unwrap();

    assert_writes_escaped(&String::from_utf8(listed.stdout).unwrap());
}

#[test]
fn the_json_of_grant_list_shows_a_write_path_as_the_question_does() {
    let setup = Setup::new();
    write(&setup.checkout().join("mxv.toml"), HOSTILE_WRITES);

    let (exit, document) = setup.piped(&["grant", "--list"]);

    assert_eq!(exit, 0, "{document}");
    let asks = document["data"]["repositories"][0]["asks"][0]
        .as_str()
        .unwrap();
    assert!(asks.contains("write to \"co\\u{200b}py\" in"), "{document}");
}

#[test]
fn a_write_path_with_an_escape_sequence_is_refused_before_the_grant_question() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\npermissions = { write = [\"era\\u001b[2Kse\"] }\n",
    );

    let listed = setup
        .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
        .args(["grant", "--list"])
        .timeout(DEADLINE)
        .output()
        .unwrap();
    let (exit, shown) = setup.typed_yes(&["up", "-w", "triage"], None);

    let listed = String::from_utf8(listed.stdout).unwrap();
    assert!(
        listed.contains("Skipped triage: ")
            && listed.contains("holds a quote or a control character"),
        "{listed:?}"
    );
    assert_plain(&listed);
    assert_ne!(exit, 0, "{shown}");
    assert!(!shown.contains("[y/N]"), "{shown:?}");
    assert!(setup.grant_files().is_empty());
}

#[test]
fn a_refused_removal_and_an_archive_with_yes_escape_a_line_separator_in_a_path() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(
        &checkout.join("mxv.toml"),
        "disposable = [\"li\\u2028ne/\"]\n",
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
    write(&checkout.join(".git/info/exclude"), "li*ne/\n");
    write(&checkout.join("li\u{2028}ne/output"), "built");

    // The removal refuses the path, and the archive keeps it.
    for (args, exit) in [
        (["remove", "triage", "--yes"].as_slice(), 1),
        (&["archive", "-w", "triage", "--yes"], 0),
    ] {
        let output = setup
            .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
            .args(args)
            .timeout(DEADLINE)
            .output()
            .unwrap();
        let printed = format!(
            "{}{}",
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap()
        );
        assert_eq!(output.status.code(), Some(exit), "{args:?}: {printed}");
        assert!(printed.contains("li\\u{2028}ne/"), "{args:?}: {printed:?}");
        assert!(!printed.contains('\u{2028}'), "{args:?}: {printed:?}");
    }
}

/// Fails unless `text` shows `li`, a line separator and `ne`, `co`, a
/// zero-width space and `py`, and `re`, U+202E and `verse` in their escaped
/// form, and holds no raw one.
fn assert_three_escaped(text: &str) {
    for shown in ["li\\u{2028}ne", "co\\u{200b}py", "re\\u{202e}verse"] {
        assert!(text.contains(shown), "{shown} is missing: {text:?}");
    }
    assert_plain(text);
    assert!(!text.contains('\u{2028}'), "{text:?}");
}

#[test]
fn the_refusals_of_up_and_restart_escape_each_write_path_in_their_text_and_their_message() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\npermissions = { write = [\"li\\u2028ne\", \"co\\u200Bpy\", \"re\\u202Everse\"] }\n",
    );

    for verb in ["up", "restart"] {
        let args = [verb, "-w", "triage"];
        let output = setup
            .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
            .args(args)
            .timeout(DEADLINE)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{verb}");
        assert_three_escaped(&String::from_utf8(output.stderr).unwrap());

        let (_, document) = setup.piped(&args);
        assert_eq!(document["code"], "mxv::permissions::not_granted");
        assert_three_escaped(document["message"].as_str().unwrap());
        assert!(
            document["fields"]["asks"][0]
                .as_str()
                .unwrap()
                .contains("li\\u{2028}ne"),
            "the field shows the path as the message does: {document}"
        );
    }
}

/// The name of a repository's directory that holds a line separator, a
/// zero-width space and U+202E.
const HOSTILE_FOLDER: &str = "li\u{2028}ne co\u{200b}py re\u{202e}verse";

/// Creates the workspace `hidden` of a repository whose directory is named
/// [`HOSTILE_FOLDER`], and returns its checkout.
fn with_hostile_folder(setup: &Setup) -> PathBuf {
    fs::rename(setup.root().join("app"), setup.root().join(HOSTILE_FOLDER)).unwrap();
    let repository = format!("./{HOSTILE_FOLDER}");
    let (exit, document) = setup.piped(&["new", "hidden", "--repo", &repository]);
    assert_eq!(exit, 0, "{document}");
    setup.root().join("mxv/hidden").join(HOSTILE_FOLDER)
}

/// Runs `mxv` with `args` without `--json` and with it, fails unless both
/// refuse with `code` and show [`HOSTILE_FOLDER`] escaped, and returns the
/// document.
fn refused_with_escapes(setup: &Setup, args: &[&str], code: &str) -> Value {
    let run = |json: Option<&str>| {
        // `--json` goes first, because each word after a task is the task's.
        setup
            .with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")))
            .args(json)
            .args(args)
            .timeout(DEADLINE)
            .output()
            .unwrap()
    };
    let output = run(None);
    assert!(!output.status.success(), "{args:?}");
    assert_three_escaped(&String::from_utf8(output.stderr).unwrap());

    let document: Value = serde_json::from_slice(&run(Some("--json")).stdout).unwrap();
    assert_eq!(document["code"], code, "{document}");
    assert_three_escaped(document["message"].as_str().unwrap());
    document
}

#[test]
fn the_refusal_of_archive_escapes_the_folder_of_a_checkout_that_it_cannot_read() {
    let setup = Setup::new();
    let checkout = with_hostile_folder(&setup);
    git(&checkout, &["switch", "--quiet", "--orphan", "empty"]);

    let document = refused_with_escapes(
        &setup,
        &["archive", "-w", "hidden", "--yes"],
        "mxv::archive::checkout_unusable",
    );

    assert_eq!(document["fields"]["folder"], HOSTILE_FOLDER, "{document}");
}

#[test]
fn the_refusal_of_restore_escapes_the_folder_of_a_checkout_whose_mirror_is_gone() {
    let setup = Setup::new();
    with_hostile_folder(&setup);
    let (_, shown) = setup.piped(&["show", "hidden", "--full"]);
    let mirror = shown["data"][0]["checkouts"][0]["mirror"].as_str().unwrap();
    let (exit, document) = setup.piped(&["archive", "-w", "hidden", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    fs::remove_dir_all(mirror).unwrap();

    refused_with_escapes(
        &setup,
        &["restore", "hidden", "--yes"],
        "mxv::restore::mirror_missing",
    );
}

#[test]
fn the_refusal_of_a_task_that_two_checkouts_hold_escapes_their_folders() {
    let setup = Setup::new();
    let first = with_hostile_folder(&setup);
    let repository = format!("./{HOSTILE_FOLDER}");
    let (exit, document) = setup.piped(&[
        "add",
        "-w",
        "hidden",
        "--repo",
        &repository,
        "--as",
        "second",
    ]);
    assert_eq!(exit, 0, "{document}");
    let task = "[tasks.check]\nargv = [\"true\"]\n";
    write(&first.join("mxv.toml"), task);
    write(&first.with_file_name("second").join("mxv.toml"), task);

    let document = refused_with_escapes(
        &setup,
        &["run", "-w", "hidden", "check"],
        "mxv::task::ambiguous",
    );

    assert_eq!(document["recovery"]["kind"], "run", "{document}");
    assert_eq!(
        document["alternatives"][0]["call"], "mxv run --workspace hidden --repo second check",
        "{document}"
    );
    assert_eq!(
        document["fields"]["checkouts"][0], HOSTILE_FOLDER,
        "{document}"
    );
}
