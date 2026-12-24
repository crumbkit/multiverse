//! What a person sees of a grant question at a terminal of 80 columns and 24
//! rows, when the list above it is longer than the terminal is high.
//!
//! The last lines of each question repeat the units that would run outside
//! the sandbox, or each secret and the unit that reads it, so a person who
//! does not scroll back still reads them beside `Grant them?`.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a repository and run the command at a terminal"
)]

#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "the tests type an answer, which `script` cannot do"
)]
mod terminal;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::terminal::script_args;

/// The rows of the terminal.
const ROWS: usize = 24;

/// The columns of the terminal.
const COLUMNS: usize = 80;

/// The words at the end of a long path or reference.
const LONG_NAME: &str = "the last book of the long shelf in the reading room";

/// A temporary directory with the workspace `triage` of the repository `app`.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    /// Returns the setup whose checkout holds the files `files`, by path.
    fn new(files: &[(&str, String)]) -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repository(&setup.root());
        let new = ["new", "triage", "--repo", "app", "--no-sweep"];
        let made = setup
            .command(env!("CARGO_BIN_EXE_mxv"))
            .args(new)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        for (path, text) in files {
            write(&setup.root().join("mxv/triage/app").join(path), text);
        }
        setup
    }

    /// Returns the real path of the temporary directory.
    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Returns `program` with only the variables of a run.
    fn command(&self, program: &str) -> Command {
        let root = self.root();
        let mut command = Command::new(program);
        command
            .current_dir(&root)
            .env_clear()
            .env("HOME", root.join("home"))
            .env("PATH", PATH)
            .env("MXV_ROOT", root.join("mxv"))
            .envs(GIT_ENV.iter().copied());
        for name in ["CONFIG", "STATE", "DATA", "CACHE"] {
            command.env(format!("XDG_{name}_HOME"), root.join(name.to_lowercase()));
        }
        command
    }

    /// Runs `mxv` with `args` at the terminal, types each of `answers` at a
    /// question, and returns the text up to the end of each question.
    fn questions(&self, args: &[&str], answers: &[&str]) -> Vec<String> {
        let sized = format!("stty rows {ROWS} cols {COLUMNS}; exec \"$@\"");
        let mut words = vec!["sh".to_owned(), "-c".to_owned(), sized, "sh".to_owned()];
        words.push(env!("CARGO_BIN_EXE_mxv").to_owned());
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        let mut child = self
            .command("script")
            .args(script_args(&words))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (mut shown, mut chunk) = (Vec::new(), [0; 4096]);
        let (mut found, mut answers) = (Vec::new(), answers.iter());
        loop {
            let count = stdout.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            shown.extend_from_slice(&chunk[..count]);
            let text = String::from_utf8_lossy(&shown).replace("\r\n", "\n");
            if text.ends_with("? [y/N] ") {
                found.push(text);
                shown.clear();
                writeln!(stdin, "{}", answers.next().unwrap()).unwrap();
            }
        }
        drop(stdin);
        child.wait().unwrap();
        assert!(answers.next().is_none(), "{found:#?}");
        found
    }
}

/// Writes `text` to the file at `path`.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Returns the last rows of `text` that the terminal shows, where a longer
/// line goes on in the next row.
fn last_rows(text: &str) -> String {
    let rows: Vec<String> = text
        .split('\n')
        .flat_map(|line| {
            let characters: Vec<char> = line.chars().collect();
            let rows = characters.chunks(COLUMNS).map(|row| row.iter().collect());
            let rows: Vec<String> = rows.collect();
            if rows.is_empty() {
                vec![String::new()]
            } else {
                rows
            }
        })
        .collect();
    rows[rows.len().saturating_sub(ROWS)..].join("\n")
}

/// Returns a manifest with `outside` units outside the sandbox and one inside
/// it, whose write paths fill more rows than the terminal has.
fn padded(outside: usize) -> String {
    let mut text = String::new();
    for index in 0..outside {
        text.push_str(&format!("[processes.api-{index}]\nargv = [\"true\"]\n"));
    }
    let blank = " ".repeat(600);
    let paths: Vec<String> = (0..12)
        .map(|index| format!("\"{index}/{}{blank}{LONG_NAME}\"", "long/".repeat(40)))
        .collect();
    text.push_str(&format!(
        "[processes.web]\nargv = [\"true\"]\npermissions = {{ write = [{}] }}\n",
        paths.join(", ")
    ));
    text
}

#[test]
fn the_last_rows_of_a_permission_question_name_each_unit_outside_the_sandbox() {
    let setup = Setup::new(&[("mxv.toml", padded(1))]);
    for (args, names) in [
        (["up", "--workspace", "triage"].as_slice(), "api-0"),
        (&["restart", "--workspace", "triage"], "api-0"),
        (&["grant", "triage"], "api-0 of \"app\""),
        (&["grant", "--all"], "api-0 of \"app\""),
    ] {
        let question = setup.questions(args, &["n"]).remove(0);

        let shown = last_rows(&question);
        assert!(!shown.contains("asks for these permissions"), "{shown}");
        assert!(
            shown.contains(&format!(
                "\n1 unit would run outside the sandbox: {names}.\nGrant"
            )),
            "{args:?}: {shown}"
        );
    }
}

#[test]
fn a_question_about_many_units_outside_the_sandbox_gives_their_number_and_names_the_list() {
    let setup = Setup::new(&[("mxv.toml", padded(11))]);

    let question = setup
        .questions(&["up", "--workspace", "triage"], &["n"])
        .remove(0);

    assert!(
        last_rows(&question).contains(
            "\n11 units would run outside the sandbox. Read the list above, which names them.\nGrant them?"
        ),
        "{question}"
    );
}

/// The reference that a person has to see.
const REFERENCE: &str = "op://Personal/AWS root/secret";

/// Returns a manifest with a unit that reads `count` secrets, and its starmap
/// file, whose first reference is [`REFERENCE`] and whose other ones are long.
fn secrets(count: usize) -> [(&'static str, String); 2] {
    let manifest = "[processes.api]\nargv = [\"true\"]\npermissions = {}\n";
    let mut spec = String::new();
    for index in 0..count {
        let reference = if index == 0 {
            REFERENCE.to_owned()
        } else {
            let filler = "padding ".repeat(250);
            format!("op://vault/{filler}{LONG_NAME}/{index}")
        };
        spec.push_str(&format!(
            "[variables.SECRET_{index:02}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"{reference}\" }}\n\n"
        ));
    }
    [("mxv.toml", manifest.to_owned()), ("starmap.toml", spec)]
}

#[test]
fn the_last_rows_of_a_secret_question_repeat_each_reference_and_the_unit_that_reads_it() {
    let setup = Setup::new(&secrets(3));

    let questions = setup.questions(&["up", "--workspace", "triage"], &["y", "n"]);

    let shown = last_rows(questions.last().unwrap());
    assert!(!shown.contains("asks mxv to read these secrets"), "{shown}");
    assert!(
        shown.contains(&format!(
            "\nA yes lets mxv read 3 secrets:\n  api reads \"{REFERENCE}\" in 1password\n  api reads \"op://vault/padding padding padding paddi\" … \" of the long shelf"
        )),
        "{shown}"
    );
    assert!(
        shown.contains("characters, in full above) in 1password\nGrant them?"),
        "{shown}"
    );
}

#[test]
fn a_question_about_many_secrets_gives_their_number_and_names_the_list() {
    let setup = Setup::new(&secrets(11));

    let questions = setup.questions(&["up", "--workspace", "triage"], &["y", "n"]);

    assert!(
        last_rows(questions.last().unwrap()).contains(
            "\nA yes lets mxv read 11 secrets. Read the list above, which names each one.\nGrant them?"
        ),
        "{questions:#?}"
    );
}
