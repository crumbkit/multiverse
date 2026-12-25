//! Tests of the command line that mxv teaches for entering a workspace. sh,
//! bash and zsh take `cd ""` as a success, and fish refuses it, so the line
//! runs `mxv cd` once on its own first, and a failure there stops it. One
//! test reads every text that mxv ships or prints, and the others run the
//! taught lines in sh, bash, zsh and fish.

#![cfg(test)]
#![cfg(unix)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that mxv ships and those that it writes in a workspace"
)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

/// The start of a command substitution that runs `mxv cd`. fish also takes
/// it without a dollar sign.
const INNER: &str = "(mxv cd ";

/// Returns `text` with each run of white space as one space, without the
/// slashes that start a line of a Rust comment and the backslash that breaks
/// a line of a Rust string, and with the quotation marks that a Rust or JSON
/// string escapes as plain ones.
fn flat(text: &str) -> String {
    let words: Vec<&str> = text
        .lines()
        .flat_map(|line| {
            let line = line.trim();
            let line = ["///", "//!", "//"]
                .iter()
                .find_map(|slashes| line.strip_prefix(slashes))
                .unwrap_or(line);
            line.strip_suffix('\\').unwrap_or(line).split_whitespace()
        })
        .collect();
    words.join(" ").replace("\\\"", "\"")
}

/// Returns the line that mxv teaches for `words`, the arguments of `mxv cd`.
fn taught(words: &str) -> String {
    format!("mxv cd {words} && cd \"$(mxv cd {words})\"")
}

/// Returns the arguments of the `mxv cd` that `code` runs, which may have
/// flags of mxv before `cd`, or `None` when it runs another command.
fn cd_words(code: &str) -> Option<&str> {
    let words = code.trim_start().strip_prefix("mxv ")?;
    if words.starts_with('-') {
        return words.split_once(" cd ").map(|(_, words)| words);
    }
    words.strip_prefix("cd ")
}

/// Returns the arguments of each `mxv cd` that `text` runs in a command
/// substitution, with whether the taught line holds it. A substitution is in
/// parentheses, or in the backquotes right after a `cd`. Other backquotes
/// quote code in Markdown.
fn entries(text: &str) -> Vec<(String, bool)> {
    let text = flat(text);
    text.match_indices(['(', '`'])
        .filter_map(|(at, open)| {
            let before = &text[..at];
            let close = if open == "(" { ')' } else { '`' };
            if close == '`' && !(before.ends_with("cd ") || before.ends_with("cd \"")) {
                return None;
            }
            let code = text[at + 1..].split(close).next().unwrap();
            let words = cd_words(code)?;
            let line = taught(words);
            let held = at
                .checked_sub(line.find(INNER).unwrap())
                .and_then(|start| text.get(start..))
                .is_some_and(|text| text.starts_with(&line));
            Some((words.to_owned(), held))
        })
        .collect()
}

/// Returns the files below `dir` whose text mxv ships or prints: the
/// documents, the skills, the sources and the recorded output. It leaves out
/// the sources of tests.
fn texts(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" {
                found.extend(texts(&path));
            }
            continue;
        }
        let test =
            name.ends_with("tests.rs") || path.components().any(|part| part.as_os_str() == "tests");
        let read = match path.extension().and_then(|extension| extension.to_str()) {
            Some("rs") => !test,
            Some("md" | "txt" | "stderr" | "json" | "toml") => true,
            _ => false,
        };
        if read {
            found.push(path);
        }
    }
    found.sort();
    found
}

#[test]
fn every_text_checks_mxv_cd_before_it_enters_a_workspace() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let (mut teach, mut unchecked) = (Vec::new(), Vec::new());
    for path in texts(&root) {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        for (words, held) in entries(&fs::read_to_string(&path).unwrap()) {
            if held {
                teach.push(file.clone());
            } else {
                unchecked.push(format!("{file}: `mxv cd {words}`"));
            }
        }
    }
    assert!(
        unchecked.is_empty(),
        "`cd \"\"` succeeds in sh, bash and zsh, so each of these stays in the \
         current directory there when mxv cd fails; write {}:\n{}",
        taught("NAME"),
        unchecked.join("\n")
    );
    for file in [
        "README.md",
        "crates/multiverse/src/record/agents.rs",
        "crates/mxv/docs/commands.md",
        "crates/mxv/skills/mxv/SKILL.md",
        "crates/mxv/src/cli.rs",
        "crates/mxv/tests/golden/help/mxv-cd-help.txt",
    ] {
        assert!(teach.iter().any(|name| name == file), "{file}: {teach:?}");
    }
}

#[test]
fn the_check_finds_a_line_without_mxv_cd_in_front() {
    for (text, held) in [
        ("mxv cd NAME && cd \"$(mxv cd NAME)\"", true),
        ("mxv cd NAME &&\n  cd \\\"$(mxv cd NAME)\\\"", true),
        ("cd \"$(mxv cd NAME)\"", false),
        ("cd \"$(mxv\n  cd NAME)\"", false),
        ("cd (mxv cd NAME)", false),
        ("mxv cd NAME; cd \"$(mxv cd NAME)\"", false),
        ("mxv cd OTHER && cd \"$(mxv cd NAME)\"", false),
        ("mxv cd NAME &&\n/// cd \"$(mxv\n/// cd NAME)\"", true),
        ("/// cd \"$(mxv\n    /// cd NAME)\"", false),
        ("//! cd \"$(mxv\n//! cd NAME)\"", false),
        ("\"cd \\\"$(mxv \\\n  cd NAME)\\\"\"", false),
        ("cd \"`mxv cd NAME`\"", false),
        ("cd `mxv cd NAME`", false),
        ("cd \"$(mxv --no-input cd NAME)\"", false),
        ("cd \"$(mxv --fields path cd NAME)\"", false),
    ] {
        assert_eq!(entries(text), [("NAME".to_owned(), held)], "{text}");
    }
    for text in ["`mxv cd NAME` prints it", "$(mxv list)", "(mxv prints it)"] {
        assert_eq!(entries(text), [], "{text}");
    }
}

#[test]
fn the_check_reads_the_recorded_standard_error() {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/examples");
    let read = texts(&golden);
    assert!(
        read.iter()
            .any(|path| path.extension().is_some_and(|name| name == "stderr")),
        "{read:?}"
    );
}

/// A temporary directory with the workspace `triage` of the repository
/// `app`.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repository(&setup.root());
        setup.mxv(&["new", "triage", "--repo", "app"]);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    /// Returns `program` at the root, with every directory of mxv below it
    /// and the built mxv first on `PATH`.
    fn command(&self, program: &Path) -> Command {
        let root = self.root();
        let mxv = Path::new(env!("CARGO_BIN_EXE_mxv")).parent().unwrap();
        Command::new(program)
            .current_dir(&root)
            .env_clear()
            .envs(GIT_ENV.iter().copied())
            .env("PATH", format!("{}:{PATH}", mxv.display()))
            .env("HOME", root.join("home"))
            .env("MXV_ROOT", root.join("mxv"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CACHE_HOME", root.join("cache"))
    }

    /// Runs `mxv` with `args`, which succeeds, and returns what it printed.
    fn mxv(&self, args: &[&str]) -> String {
        let command = self.command(Path::new(env!("CARGO_BIN_EXE_mxv")));
        let output = command.args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs `line` in `shell`, and returns whether it succeeded and the
    /// lines that it printed.
    fn run(&self, shell: &Path, line: &str) -> (bool, Vec<String>) {
        let output = self.command(shell).args(["-c", line]).output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        (
            output.status.success(),
            printed.lines().map(str::to_owned).collect(),
        )
    }
}

/// Returns sh, and each of bash, zsh and fish that the `PATH` of the test run
/// holds.
fn shells() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap();
    let found: Vec<PathBuf> = ["sh", "bash", "zsh", "fish"]
        .iter()
        .filter_map(|name| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(name))
                .find(|file| file.is_file())
        })
        .collect();
    assert!(found[0].ends_with("sh"), "{found:?}");
    found
}

/// Returns the line for the workspace `name` as each text of mxv gives it: the
/// `AGENTS.md` of the workspace `triage`, the help of `mxv cd` and the skill,
/// with `name` in place of the name there.
fn lines(setup: &Setup, name: &str) -> Vec<String> {
    let agents = fs::read_to_string(setup.workspace().join("AGENTS.md")).unwrap();
    [
        (agents, "triage"),
        (setup.mxv(&["cd", "--help"]), "NAME"),
        (setup.mxv(&["skills", "print"]), "NAME"),
    ]
    .iter()
    .map(|(text, word)| {
        let text = flat(text);
        let line = text
            .split('`')
            .find(|span| span.contains(INNER))
            .unwrap_or_else(|| panic!("no line enters a workspace: {text}"));
        assert!(line.contains(word), "{line}");
        line.replace(word, name)
    })
    .collect()
}

#[test]
fn the_taught_line_ends_in_the_workspace_in_each_shell() {
    let setup = Setup::new();
    let workspace = setup.workspace().display().to_string();
    for shell in shells() {
        for line in lines(&setup, "triage") {
            let (succeeded, printed) = setup.run(&shell, &format!("{line} && pwd"));

            let shell = shell.display();
            assert!(succeeded, "{shell}: {line}: {printed:?}");
            assert_eq!(printed.last(), Some(&workspace), "{shell}: {line}");
        }
    }
}

#[test]
fn the_taught_line_stops_what_follows_in_each_shell_when_no_workspace_has_the_name() {
    let setup = Setup::new();
    let root = setup.root().display().to_string();
    for shell in shells() {
        for line in lines(&setup, "missing") {
            let (succeeded, printed) = setup.run(&shell, &format!("{line} && echo ran"));
            let (_, place) = setup.run(&shell, &format!("{line}; pwd"));

            let shell = shell.display();
            assert!(!succeeded, "{shell}: {line}");
            assert!(printed.is_empty(), "{shell}: {line}: {printed:?}");
            assert_eq!(place, [root.as_str()], "{shell}: {line}");
        }
    }
}
