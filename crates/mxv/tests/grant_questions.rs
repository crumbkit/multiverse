//! The last 24 rows of the questions about permissions, secrets and checks, at
//! terminals of 80, 60 and 40 columns, when the list of the question is longer
//! than the terminal is high.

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

/// The columns of the terminals that each question is read at.
const WIDTHS: [usize; 3] = [80, 60, 40];

/// The words of a long name, in plain letters and in letters that take two
/// columns.
const WORDS: [&str; 2] = ["shelf ", "本棚の"];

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

    /// Runs `mxv` with `args` at a terminal of `columns`, types each of
    /// `answers` at a question, and returns the last rows that the terminal
    /// shows at the end of each question.
    fn questions(&self, columns: usize, args: &[&str], answers: &[&str]) -> Vec<String> {
        let sized = format!("stty rows {ROWS} cols {columns}; exec \"$@\"");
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
                found.push(last_rows(&text, columns));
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

/// Returns the last rows of `text` that a terminal of `columns` shows, where a
/// longer line goes on in the next row.
fn last_rows(text: &str, columns: usize) -> String {
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let (mut row, mut width) = (String::new(), 0);
        for character in line.chars() {
            let wide = if character.is_ascii() { 1 } else { 2 };
            if width + wide > columns {
                rows.push(std::mem::take(&mut row));
                width = 0;
            }
            row.push(character);
            width += wide;
        }
        rows.push(row);
    }
    rows[rows.len().saturating_sub(ROWS)..].join("\n")
}

/// Returns `shown` without the breaks between rows, so a line that goes on in
/// the next row reads as one.
fn unbroken(shown: &str) -> String {
    shown.replace('\n', "")
}

/// Returns a manifest with `outside` units outside the sandbox and one inside
/// it, whose write paths fill more rows than the terminal has.
fn units(outside: usize) -> String {
    let mut text = String::new();
    for index in 0..outside {
        text.push_str(&format!("[processes.api-{index}]\nargv = [\"true\"]\n"));
    }
    let paths: Vec<String> = (0..30)
        .map(|index| format!("\"{index}/{}\"", "shelf/".repeat(40)))
        .collect();
    text.push_str(&format!(
        "[processes.web]\nargv = [\"true\"]\npermissions = {{ write = [{}] }}\n",
        paths.join(", ")
    ));
    text
}

#[test]
fn the_last_rows_of_a_permission_question_name_each_unit_outside_the_sandbox() {
    let setup = Setup::new(&[("mxv.toml", units(1))]);
    for columns in WIDTHS {
        for (args, of) in [
            (["up", "--workspace", "triage"].as_slice(), ""),
            (&["restart", "--workspace", "triage"], ""),
            (&["grant", "triage"], " of \"app\""),
            (&["grant", "--all"], " of \"app\""),
        ] {
            let shown = setup.questions(columns, args, &["n"]).remove(0);

            assert!(!shown.contains("for these permissions"), "{shown}");
            assert!(
                unbroken(&shown).contains(&format!(
                    "In short:  api-0{of}, outside the sandbox  web{of}, in the sandbox1 of 2 units would run outside the sandbox.Grant"
                )),
                "{columns}, {args:?}: {shown}"
            );
        }
    }
}

#[test]
fn a_question_about_many_units_names_the_first_few_and_gives_the_number_of_the_others() {
    let setup = Setup::new(&[("mxv.toml", units(11))]);
    for columns in WIDTHS {
        let up = ["up", "--workspace", "triage"];
        let shown = setup.questions(columns, &up, &["n"]).remove(0);

        assert!(
            unbroken(&shown).contains(
                "  api-3, outside the sandbox  and 7 more, 6 of them outside the sandbox, which the list above names11 of 12 units would run outside the sandbox.Grant them?"
            ),
            "{columns}: {shown}"
        );
    }
}

/// The reference that a person has to see.
const REFERENCE: &str = "op://library/reading list/key";

/// Returns a manifest with the units `web`, which is sandboxed, and `zoo`,
/// which is not, and their starmap file: `web` reads `count` references that
/// repeat `words`, and `zoo` reads [`REFERENCE`].
fn secrets(count: usize, words: &str) -> [(&'static str, String); 3] {
    let manifest = "[processes.web]\nargv = [\"true\"]\npermissions = {}\n\n[processes.zoo]\nargv = [\"true\"]\nstarmap = \"zoo.toml\"\n";
    let variable = |name: &str, reference: &str| {
        format!(
            "[variables.{name}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"{reference}\" }}\n\n"
        )
    };
    let web: Vec<String> = (0..count)
        .map(|index| {
            let long = words.repeat(100 / words.chars().count());
            variable(
                &format!("SECRET_{index:02}"),
                &format!("op://library/{long}/{index}"),
            )
        })
        .collect();
    [
        ("mxv.toml", manifest.to_owned()),
        ("starmap.toml", web.concat()),
        ("zoo.toml", variable("KEY", REFERENCE)),
    ]
}

#[test]
fn the_last_rows_of_a_secret_question_name_the_unit_outside_the_sandbox_first() {
    for words in WORDS {
        for (count, total) in [(8, 9), (12, 13)] {
            let setup = Setup::new(&secrets(count, words));
            for columns in WIDTHS {
                let up = ["up", "--workspace", "triage"];
                // The first question grants the permissions, once.
                let first = columns == WIDTHS[0];
                let answers: &[&str] = if first { &["y", "n"] } else { &["n"] };
                let shown = setup.questions(columns, &up, answers).pop().unwrap();

                assert!(!shown.contains("these secrets"), "{shown}");
                let line = unbroken(&shown);
                assert!(
                    line.contains(&format!(
                        "In short:  zoo, outside the sandbox, reads \"{REFERENCE}\" in 1password"
                    )),
                    "{columns}: {shown}"
                );
                let ending = line.split("In short:").last().unwrap();
                let named = ending.matches("  web reads ").count();
                assert!(
                    named + 1 == total
                        || line.contains(&format!(
                            "  and {} more, which the list above names",
                            total - named - 1
                        )),
                    "{columns}: {shown}"
                );
                assert!(
                    line.contains(&format!("A yes lets mxv read {total} secrets.Grant them?")),
                    "{columns}: {shown}"
                );
            }
        }
    }
}

#[test]
fn the_last_rows_of_the_preflight_question_name_each_check_that_a_yes_runs() {
    for words in WORDS {
        let mut manifest = "[processes.web]\nargv = [\"true\"]\n\n[secrets.a_first]\ncheck = [\"sh\", \"-c\", \"exit 1\"]\nsign_in = \"library sign-in\"\n\n".to_owned();
        manifest.push_str(&format!(
            "[secrets.b_second]\ncheck = [\"true\", \"{}\"]\nsign_in = \"library sign-in\"\n",
            words.repeat(500)
        ));
        let setup = Setup::new(&[("mxv.toml", manifest)]);
        for columns in WIDTHS {
            let preflight = ["preflight", "--workspace", "triage"];
            let shown = setup.questions(columns, &preflight, &["n"]).remove(0);

            assert!(!shown.contains("declares these secrets"), "{shown}");
            let line = unbroken(&shown);
            assert!(
                line.contains("In short:  a_first: \"sh -c exit 1\"  b_second: \"true "),
                "{columns}: {shown}"
            );
            assert!(line.contains(" characters, in full above)A yes runs 2 checks outside the sandbox, with everything your account can reach.Run these checks now"), "{columns}: {shown}");
        }
    }
}
