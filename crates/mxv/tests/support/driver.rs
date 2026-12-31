//! The driver of the tests that take the next steps of a refusal: it
//! provokes the refusal, takes each step as mxv prints it, from outside the
//! workspace, and runs the refused command again until it has done its work.
//! A file that mounts it also mounts `grants`, `support` and `terminal`.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::grants;
use crate::support::{GIT_ENV, PATH, git, repository};
use crate::terminal::{document, script_args};

/// Writes `text` to the file at `path`, and creates its directory.
pub(crate) fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(crate) fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// A temporary directory with the repository `app` and, below `mxv/`, the
/// workspace `triage` of it.
pub(crate) struct Setup {
    pub(crate) dir: TempDir,
    /// The `PATH` of each run.
    pub(crate) path: String,
}

/// How a workspace's checkout is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A clone, as `mxv new` makes it.
    Clone,
    /// A worktree of the repository, as an older mxv made it.
    Worktree,
}

impl Setup {
    pub(crate) fn new() -> Self {
        Self::of(Kind::Clone)
    }

    pub(crate) fn of(kind: Kind) -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
            path: PATH.to_owned(),
        };
        let source = repository(&setup.root());
        match kind {
            Kind::Clone => setup.done(&["new", "triage", "--repo", "app"]),
            Kind::Worktree => setup.worktree(&source),
        }
        setup
    }

    pub(crate) fn worktree(&self, source: &Path) {
        let checkout = self.checkout();
        fs::create_dir_all(self.workspace()).unwrap();
        let at = checkout.to_str().unwrap();
        git(
            source,
            &[
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                "triage",
                at,
                "origin/main",
            ],
        );
        let record = json!({
            "version": 1,
            "name": "triage",
            "path": self.workspace(),
            "checkouts": [{
                "name": "app",
                "backend": "git",
                "source": source,
                "path": checkout,
                "branch": "triage",
                "base": "refs/remotes/origin/main",
                "commit": self.head(),
            }],
        });
        write(&self.record(), &record.to_string());
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub(crate) fn source(&self) -> PathBuf {
        self.root().join("app")
    }

    pub(crate) fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    pub(crate) fn checkout(&self) -> PathBuf {
        self.workspace().join("app")
    }

    pub(crate) fn record(&self) -> PathBuf {
        self.root().join("state/mxv/workspaces/triage.json")
    }

    pub(crate) fn head(&self) -> String {
        git(&self.checkout(), &["rev-parse", "HEAD"])
            .trim()
            .to_owned()
    }

    /// Commits a file in the checkout, and returns the commit.
    pub(crate) fn commit(&self) -> String {
        write(&self.checkout().join("local.txt"), "only here\n");
        git(&self.checkout(), &["add", "local.txt"]);
        git(&self.checkout(), &["commit", "--quiet", "-m", "Local"]);
        self.head()
    }

    /// Returns the variables of each run, with `path` as its `PATH`.
    pub(crate) fn variables(&self, path: &str) -> Vec<(String, String)> {
        let root = self.root();
        let directories = [
            ("HOME", "home"),
            ("MXV_ROOT", "mxv"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
        ]
        .map(|(name, dir)| (name.to_owned(), root.join(dir).display().to_string()));
        let git = GIT_ENV
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        directories
            .into_iter()
            .chain(git)
            .chain([("PATH".to_owned(), path.to_owned())])
            .collect()
    }

    /// Returns `command` at the root with the variables of each run.
    pub(crate) fn with_variables(&self, command: Command, path: &str) -> Command {
        command
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables(path))
    }

    /// Runs `mxv` with `args` and `--json` at the root, which is outside the
    /// workspace, and returns the exit code and the document.
    pub(crate) fn run(&self, args: &[&str]) -> (i32, Value) {
        self.run_with(args, &self.path)
    }

    pub(crate) fn run_with(&self, args: &[&str], path: &str) -> (i32, Value) {
        grants::before(&self.root().join("state/mxv"), args);
        let command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .arg("--json");
        let output = self.with_variables(command, path).output().unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args` at the root, without `--json` and without the
    /// grants that a person would give, and returns what it printed.
    pub(crate) fn output(&self, args: &[&str]) -> std::process::Output {
        let command = Command::new(env!("CARGO_BIN_EXE_mxv")).args(args);
        self.with_variables(command, &self.path).output().unwrap()
    }

    /// Runs `mxv` with `args` and `--json` in the checkout, and returns the
    /// document.
    pub(crate) fn inside(&self, args: &[&str]) -> Value {
        let command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .arg("--json");
        let command = self.with_variables(command, &self.path);
        let output = command.current_dir(self.checkout()).output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Runs `mxv` with `args` as [`Setup::output`] does, with the grants, and
    /// returns the exit code and standard error.
    pub(crate) fn run_text(&self, args: &[&str]) -> (i32, String) {
        grants::before(&self.root().join("state/mxv"), args);
        let output = self.output(args);
        let text = String::from_utf8(output.stderr).unwrap();
        (output.status.code().unwrap(), text)
    }

    /// Runs `mxv` with `args`, which finishes.
    pub(crate) fn done(&self, args: &[&str]) {
        let (exit, document) = self.run(args);
        assert_eq!(exit, 0, "{args:?}: {document}");
    }

    /// Runs `mxv` with `args`, which fails with `code`, and returns its steps,
    /// the recovery first.
    pub(crate) fn refused(&self, args: &[&str], code: &str) -> Vec<Value> {
        let (exit, document) = self.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["code"], code, "{document}");
        steps(&document)
    }

    /// Answers yes to `mxv` with `args` in a terminal, once it asks, and
    /// returns the exit code and the document.
    pub(crate) fn answered(&self, args: &[&str]) -> (i32, Value) {
        let (_, code, document) = self.asked(args);
        (code, document)
    }

    /// Does as [`Setup::answered`] does, and also returns what the terminal
    /// showed up to the end of the question.
    pub(crate) fn asked(&self, args: &[&str]) -> (String, i32, Value) {
        let words: Vec<String> = std::iter::once(env!("CARGO_BIN_EXE_mxv"))
            .chain(args.iter().copied())
            .chain(["--json"])
            .map(str::to_owned)
            .collect();
        let mut child = std::process::Command::new("script")
            .args(script_args(&words))
            .current_dir(self.root())
            .env_clear()
            .envs(self.variables(&self.path))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut shown, mut chunk) = (Vec::new(), [0; 4096]);
        while !String::from_utf8_lossy(&shown).contains("[y/N]") {
            let count = stdout.read(&mut chunk).unwrap();
            let text = String::from_utf8_lossy(&shown);
            assert_ne!(count, 0, "{args:?} ended before it asked: {text}");
            shown.extend_from_slice(&chunk[..count]);
        }
        writeln!(stdin, "y").unwrap();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        drop(stdin);
        let code = child.wait().unwrap().code().unwrap();
        let question = String::from_utf8(shown).unwrap();
        (question, code, document(&args.join(" "), &rest))
    }

    /// Takes `step`, whose repair the test has made, with `values` in place
    /// of the placeholders, and returns the exit code and the document. A
    /// `retry` runs `caller`, the refused command, and a command that asks
    /// without a terminal is run as its own refusal says.
    pub(crate) fn take(
        &self,
        step: &Value,
        caller: &[&str],
        values: &[(&str, &str)],
    ) -> (i32, Value) {
        let step = if step["kind"] == "after" {
            &step["then"]
        } else {
            step
        };
        if step["kind"] == "retry" {
            return self.run(caller);
        }
        let line = step["call"].as_str().unwrap_or_else(|| panic!("{step}"));
        let words: Vec<&str> = line
            .split(' ')
            .skip(1)
            // A refusal of `mxv --json` repeats the flag.
            .filter(|word| *word != "--json")
            .map(|word| {
                let value = values.iter().find(|(name, _)| *name == word);
                value.map_or(word, |(_, value)| *value)
            })
            .collect();
        if step["kind"] == "terminal" {
            return self.answered(&words);
        }
        let (exit, document) = self.run(&words);
        if document["code"] == "mxv::confirmation::needs_yes" {
            assert!(!words.contains(&"--yes"), "{document}");
            return self.take(&document["recovery"], caller, values);
        }
        (exit, document)
    }

    /// Takes `step`, which succeeds, and then runs `caller`, which succeeds
    /// too.
    pub(crate) fn follow(&self, step: &Value, caller: &[&str]) {
        let (exit, document) = self.take(step, caller, &[]);
        assert_eq!(exit, 0, "{step}: {document}");
        self.done(caller);
    }

    /// Moves `from` away, and returns where it is.
    pub(crate) fn moved(&self, from: &Path) -> PathBuf {
        let to = self.root().join("moved");
        fs::rename(from, &to).unwrap();
        to
    }
}

/// Returns the steps of `failure`, the recovery first.
pub(crate) fn steps(failure: &Value) -> Vec<Value> {
    let others = failure["alternatives"].as_array().into_iter().flatten();
    std::iter::once(&failure["recovery"])
        .chain(others)
        .cloned()
        .collect()
}

/// Returns the command line of `step`, or `retry`.
pub(crate) fn line(step: &Value) -> &str {
    let step = if step["kind"] == "after" {
        &step["then"]
    } else {
        step
    };
    step["call"]
        .as_str()
        .unwrap_or_else(|| step["kind"].as_str().unwrap())
}

pub(crate) fn lines(steps: &[Value]) -> Vec<&str> {
    steps.iter().map(line).collect()
}

/// Returns the repair of `step`.
pub(crate) fn repair(step: &Value) -> &str {
    step["repair"].as_str().unwrap()
}

/// Runs the git command that the repair of `step` holds between backticks,
/// with `value` in place of its placeholder.
pub(crate) fn run_git(step: &Value, value: &str) {
    let command = repair(step).split('`').nth(1).unwrap();
    let words: Vec<&str> = command
        .split(' ')
        .skip(1)
        .map(|word| if word.starts_with('<') { value } else { word })
        .collect();
    assert!(command.starts_with("git "), "{command}");
    git(Path::new("/"), &words);
}

/// Checks that a person takes `step` in a terminal.
pub(crate) fn for_a_person(step: &Value) {
    assert_eq!(step["then"]["kind"], "terminal", "{step}");
    assert!(!line(step).contains("--yes"), "{step}");
}
