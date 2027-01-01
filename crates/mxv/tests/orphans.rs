//! End-to-end tests of what `mxv repair --orphans` names before it deletes.
//! Each test runs the built `mxv` binary in a temporary directory and answers
//! the question at a pseudo-terminal.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};

/// The id of a removed workspace that left its logs behind.
const WITH_LOGS: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// The sentence of the question about what phase's sweep removes.
const PHASE: &str = "phase's sweep first stops the processes that each run record names.";

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the state that a removed workspace left"
    )]
    fs::write(path, text).unwrap();
}

/// Returns `text` with each size, such as `(4.0 KiB)`, as `(SIZE)`, because
/// the space that a file takes differs between file systems.
fn without_sizes(text: &str) -> String {
    let mut parts = text.split('(');
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        shown.push('(');
        match part.split_once(')') {
            Some((size, rest)) if size.ends_with('B') && size.starts_with(char::is_numeric) => {
                shown.push_str("SIZE)");
                shown.push_str(rest);
            }
            _ => shown.push_str(part),
        }
    }
    shown
}

/// A temporary directory with mxv's state.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn state(&self) -> PathBuf {
        self.root().join("state/mxv")
    }

    fn logs(&self, id: &str) -> PathBuf {
        self.state().join("phase/logs").join(id)
    }

    fn run_record(&self, id: &str) -> PathBuf {
        self.state().join("phase/runs").join(format!("{id}.json"))
    }

    /// Writes a run record of `id` that names nothing to stop, which
    /// phase's sweep deletes.
    fn plant_run_record(&self, id: &str) {
        let record = json!({
            "schema": "phase/run/v8",
            "workspace": id,
            "plan_hash": "0".repeat(64),
            "keepers": [],
            "processes": [],
            "containers": [],
            "networks": [],
            "volumes": [],
        });
        write(&self.run_record(id), &record.to_string());
    }

    /// Returns the variables of each run: the workspace root, the XDG
    /// directories, and git without the person's configuration.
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
        variables.extend(
            GIT_ENV
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        variables
    }

    /// Runs `mxv` with `args` and no terminal, and returns the exit code
    /// and what it printed to standard output.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(self.root())
            .env_clear();
        for (name, value) in self.variables() {
            command = command.env(name, value);
        }
        let output = command.args(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    /// Runs `mxv` with `args` and `--json` and no terminal, and returns the
    /// exit code and the document that it printed.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let (exit, text) = self.text(&[args, &["--json"]].concat());
        let document =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{args:?}: {error}: {text}"));
        (exit, document)
    }

    /// Archives a workspace `docs` that has an ignored `.env`, deletes its
    /// pins and moves the archive aside with `mxv repair`. It returns the
    /// directory of the archive and the one of its ignored files.
    fn move_archive_aside(&self) -> (PathBuf, PathBuf) {
        repository(&self.root());
        let (exit, document) = self.json(&["new", "docs", "--repo", "app", "--no-sweep"]);
        assert_eq!(exit, 0, "{document}");
        let checkout = self.root().join("mxv/docs/app");
        write(&checkout.join(".gitignore"), ".env\n");
        git(&checkout, &["add", ".gitignore"]);
        git(&checkout, &["commit", "--quiet", "-m", "Ignore"]);
        write(&checkout.join(".env"), "SECRET=1\n");
        let (exit, document) = self.json(&["archive", "-w", "docs", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let path = self.state().join("archives/docs/archive.json");
        let text = fs::read_to_string(&path).unwrap();
        write(
            &path,
            &text.replace("\"state\": \"archived\"", "\"state\": \"retired\""),
        );
        let record: Value = serde_json::from_str(&text).unwrap();
        let checkout = &record["checkouts"][0];
        git(
            Path::new(checkout["mirror"].as_str().unwrap()),
            &["update-ref", "-d", checkout["pin"].as_str().unwrap()],
        );
        let (exit, document) = self.json(&["repair", "docs", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let aside = PathBuf::from(document["data"]["kept"][0].as_str().unwrap());
        let data = self
            .root()
            .join("data/mxv/archives")
            .join(record["id"].as_str().unwrap());
        assert!(aside.is_dir() && data.is_dir(), "{document}");
        (aside, data)
    }
}

/// A run of `mxv` that waits at its question in a terminal, which the
/// `script` program provides, because mxv asks only a terminal.
struct Asked {
    #[expect(
        clippy::disallowed_types,
        reason = "the test talks to the terminal program while it runs, which the snapshot harness cannot do"
    )]
    child: std::process::Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    /// What the terminal showed up to the end of the question, without the
    /// sizes.
    question: String,
}

impl Asked {
    /// Starts `mxv` with `args`, and returns once the question is on the
    /// terminal.
    fn start(setup: &Setup, args: &[&str]) -> Self {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv")];
        words.extend(args);
        let line = words.join(" ");
        let args: Vec<&str> = if cfg!(target_os = "macos") {
            ["-q", "-e", "/dev/null"].into_iter().chain(words).collect()
        } else {
            vec!["-q", "-e", "-c", line.as_str(), "/dev/null"]
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts mxv in a terminal, which the snapshot harness cannot make"
        )]
        let mut child = std::process::Command::new("script")
            .args(args)
            .env_clear()
            .envs(setup.variables())
            .current_dir(setup.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&shown).contains("[y/N] ") {
            let count = stdout.read(&mut chunk).unwrap();
            assert_ne!(
                count,
                0,
                "mxv ended before it asked: {}",
                String::from_utf8_lossy(&shown)
            );
            shown.extend_from_slice(&chunk[..count]);
        }
        Self {
            child,
            stdin,
            stdout,
            question: without_sizes(&String::from_utf8_lossy(&shown).replace("\r\n", "\n")),
        }
    }

    /// Answers the question, waits for the end of the run, and returns the
    /// exit code and what the terminal showed after the question, without
    /// the sizes.
    fn answer(mut self, answer: &str) -> (i32, String) {
        writeln!(self.stdin, "{answer}").unwrap();
        let mut shown = Vec::new();
        self.stdout.read_to_end(&mut shown).unwrap();
        drop(self.stdin);
        let exit = self.child.wait().unwrap().code().unwrap();
        let shown = String::from_utf8_lossy(&shown).replace("\r\n", "\n");
        (exit, without_sizes(&shown))
    }
}

#[test]
fn a_workspace_that_becomes_an_orphan_after_the_question_is_kept() {
    let setup = Setup::new();
    setup.plant_run_record(WITH_LOGS);
    write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");
    repository(&setup.root());
    let (exit, document) = setup.json(&["new", "triage", "--repo", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{document}");
    let record = setup.state().join("workspaces/triage.json");
    let stored: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    let id = stored["id"].as_str().unwrap();
    write(&setup.logs(id).join("web.log"), "ready\n");

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert!(!asked.question.contains(id), "{}", asked.question);
    fs::remove_file(&record).unwrap();
    let (exit, shown) = asked.answer("y");

    assert_eq!(exit, 0, "{shown}");
    assert!(!shown.contains(id), "{shown}");
    assert!(setup.logs(id).join("web.log").exists());
    assert!(!setup.logs(WITH_LOGS).exists());
}

#[test]
fn the_question_names_the_ignored_files_of_a_moved_aside_archive() {
    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();

    let asked = Asked::start(&setup, &["repair", "--orphans", "--delete-aside"]);
    let lines = format!(
        "an archive that mxv repair moved aside because its pins were gone (SIZE), with its ignored files:\n  \"{}\"\n  \"{}\"\n",
        aside.display(),
        data.display()
    );
    assert_eq!(
        asked.question,
        format!("mxv would delete {lines}Delete 2 paths? [y/N] ")
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(shown.contains(&format!("mxv deleted {lines}")), "{shown}");
    assert!(!aside.exists() && !data.exists());
}

#[test]
fn the_question_names_a_run_record_its_logs_and_the_service_data() {
    let setup = Setup::new();
    setup.plant_run_record(WITH_LOGS);
    write(&setup.logs(WITH_LOGS).join("web.log"), "ready\n");
    let services = setup.root().join("data/mxv/services").join(WITH_LOGS);
    write(&services.join("postgres/PG_VERSION"), "18\n");

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "mxv would delete phase's run record and logs of the workspace id {WITH_LOGS} (SIZE), which no record holds:\n  \"{}\"\n  \"{}\"\nmxv would delete \"{}\" (SIZE), the service data of the workspace id {WITH_LOGS}, which no record holds.\n{PHASE}\nService data holds a workspace's PostgreSQL databases.\nDelete 3 paths? [y/N] ",
            setup.run_record(WITH_LOGS).display(),
            setup.logs(WITH_LOGS).display(),
            services.display(),
        )
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(!setup.run_record(WITH_LOGS).exists());
    assert!(!setup.logs(WITH_LOGS).exists() && !services.exists());
}

#[test]
fn the_question_about_one_leftover_names_its_path() {
    let setup = Setup::new();
    let files = setup.state().join("runs/triage");
    write(&files.join("notes"), "left behind\n");

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "mxv would delete \"{}\" (SIZE), the run files of triage, which no workspace has.\nDelete 1 path? [y/N] ",
            files.display()
        )
    );
    let (exit, shown) = asked.answer("y");
    assert_eq!(exit, 0, "{shown}");
    assert!(!files.exists());
}

#[test]
fn the_question_names_the_mysql_databases_of_orphaned_service_data() {
    let setup = Setup::new();
    let services = setup.root().join("data/mxv/services").join(WITH_LOGS);
    write(&services.join("mysql/ibdata1"), "");
    let item = format!(
        "mxv would delete \"{}\" (SIZE), the service data of the workspace id {WITH_LOGS}, which no record holds.\n",
        services.display()
    );

    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!("{item}Service data holds a workspace's MySQL databases.\nDelete 1 path? [y/N] ")
    );
    let (exit, shown) = asked.answer("n");
    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains("mxv::confirmation::declined"), "{shown}");
    assert!(services.exists());

    write(&services.join("postgres/PG_VERSION"), "18\n");
    let asked = Asked::start(&setup, &["repair", "--orphans"]);
    assert_eq!(
        asked.question,
        format!(
            "{item}Service data holds a workspace's PostgreSQL and MySQL databases.\nDelete 1 path? [y/N] "
        )
    );
    let (exit, shown) = asked.answer("n");
    assert_eq!(exit, 1, "{shown}");
    assert!(shown.contains("mxv::confirmation::declined"), "{shown}");
    assert!(services.exists());
}
