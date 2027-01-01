//! Tests that mxv accepts each command line that its texts show an agent:
//! the skills, the help pages with their examples, the READMEs and the
//! `AGENTS.md` that mxv writes into a workspace.
//!
//! Each line goes through crumbkit's whole parser, as `mxv` runs it. That
//! parser also refuses what clap accepts, such as `--fields` beside
//! `--long`, which needs no look at a workspace. Nothing runs a command.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that mxv ships and those that it writes in a workspace"
)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::Path;

use clap::CommandFactory as _;
use crumbkit::{Sink, Unparsed};
use mxv::{Cli, TOOL};
use snapbox::cmd::Command;

use crate::support::{GIT_ENV, PATH, repository};

/// The starts of quoted text that no person or agent types: a line that mxv
/// prints, the author of mxv's commits, and the hidden commands that phase
/// starts and that no parser reads.
const NOT_TYPED: &[&str] = &["mxv stopped ", "mxv <mxv@", "mxv phase "];

/// The words that stand for a value of one form, each with such a value.
/// Any other word in angle brackets stands for a name.
const PLACEHOLDERS: &[(&str, &str)] = &[
    ("BOARD:PATH", "/board:/path"),
    ("<command>", "list"),
    ("<SIZE>", "4GiB"),
    ("<TOPIC>", "exit-codes"),
    // mxv looks a word for a repository up, and an origin needs no lookup.
    ("REPO", "github.com/acme/app"),
];

/// What a text may leave out of a command line that it only mentions, such
/// as the name after `mxv remove --force`. A mention passes when mxv accepts
/// it with one of these after it, so a conflict in it still fails.
const LEFT_OUT: &[&str] = &[
    "sample",
    "-- true",
    "sample --repo app",
    "/board:/path sample --repo app",
];

/// Returns why mxv refuses the command line `words`, or `None` when it
/// accepts it or prints help for it.
fn refused(words: &[String]) -> Option<String> {
    let mut sink = Sink::new(Vec::new(), Vec::new());
    match crumbkit::try_parse_to::<Cli>(&mut sink, Cli::command(), &TOOL, words) {
        Ok(_) => None,
        Err(Unparsed::Stopped(stop)) => {
            (stop.exit() != 0).then(|| format!("it exits with {}", stop.exit()))
        }
        Err(Unparsed::Refused(refused)) => Some(refused.message().to_owned()),
        Err(_) => Some("the parser stopped for a reason that this test does not know".to_owned()),
    }
}

/// Reports whether `words` only name a command, such as `mxv remove` or
/// `mxv proxy`.
fn names_a_command(words: &[String]) -> bool {
    let root = Cli::command();
    words
        .iter()
        .skip(1)
        .try_fold(&root, |command, word| command.find_subcommand(word))
        .is_some()
}

/// Returns `line` without its optional parts, such as `[UNIT]...`.
fn without_optional(line: &str) -> String {
    let mut kept = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('[') {
        kept.push_str(before);
        let after = after.split_once(']').map_or("", |(_, after)| after);
        rest = after.strip_prefix("...").unwrap_or(after);
    }
    kept + rest
}

/// Returns the words of `line`, with a value in place of each placeholder.
fn words(line: &str) -> Vec<String> {
    without_optional(line)
        .split_whitespace()
        .map(|word| {
            let mut word = word.strip_suffix("...").unwrap_or(word).to_owned();
            for (placeholder, value) in PLACEHOLDERS {
                word = word.replace(placeholder, value);
            }
            match (word.find('<'), word.rfind('>')) {
                (Some(start), Some(end)) if start < end => {
                    word.replace_range(start..=end, "sample");
                }
                _ => {}
            }
            word
        })
        .collect()
}

/// Returns why mxv refuses `line`, which a text shows, or `None`.
fn problem(line: &str) -> Option<String> {
    let words = words(line);
    if names_a_command(&words) {
        return None;
    }
    let message = refused(&words)?;
    let completed = LEFT_OUT.iter().any(|left_out| {
        let mut words = words.clone();
        words.extend(left_out.split(' ').map(str::to_owned));
        refused(&words).is_none()
    });
    (!completed).then_some(message)
}

/// Adds to `lines` each command line of mxv in `code`, which may join
/// several with `&&` and end with a comment.
fn add_lines(code: &str, lines: &mut Vec<String>) {
    let code = code.split(" # ").next().unwrap();
    for part in code.split(" && ").map(str::trim) {
        if part.starts_with("mxv ") && !NOT_TYPED.iter().any(|start| part.starts_with(start)) {
            lines.push(part.to_owned());
        }
    }
}

/// Returns the command lines of mxv in the Markdown `text`: those between
/// backquotes and those in a block of shell code.
fn in_markdown(text: &str) -> Vec<String> {
    let (mut lines, mut paragraph) = (Vec::new(), String::new());
    let mut block: Option<bool> = None;
    for line in text.lines().chain([""]) {
        if let Some(language) = line.trim_start().strip_prefix("```") {
            block = match block {
                Some(_) => None,
                None => Some(language == "sh"),
            };
        } else if let Some(shell) = block {
            if shell {
                add_lines(line, &mut lines);
            }
        } else if line.is_empty() {
            add_quoted(&paragraph, &mut lines);
            paragraph.clear();
        } else {
            paragraph.push_str(line.trim());
            paragraph.push(' ');
        }
    }
    lines
}

/// Adds to `lines` each command line of mxv between backquotes in `text`.
fn add_quoted(text: &str, lines: &mut Vec<String>) {
    for code in text.split('`').skip(1).step_by(2) {
        add_lines(code, lines);
    }
}

/// Returns the command lines of mxv in the help page `text`: those between
/// backquotes and its examples.
fn in_help(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut examples = false;
    for line in text.lines() {
        examples = line == "Examples:" || (examples && (line.is_empty() || line.starts_with(' ')));
        if examples && line.starts_with("  mxv ") {
            add_lines(line, &mut lines);
        } else {
            add_quoted(line, &mut lines);
        }
    }
    lines
}

/// Fails with each line of `lines`, which the text `name` shows, that mxv
/// refuses.
fn check(name: &str, lines: &[String]) {
    let refused: Vec<String> = lines
        .iter()
        .filter_map(|line| problem(line).map(|why| format!("`{line}`: {why}")))
        .collect();
    assert!(
        refused.is_empty(),
        "{name} shows command lines that mxv refuses:\n{}",
        refused.join("\n")
    );
}

/// Returns the directory of the mxv crate.
fn mxv_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn mxv_accepts_each_command_line_that_its_skills_and_readmes_show() {
    for (file, shown) in [
        (
            "skills/mxv/SKILL.md",
            "mxv status --json --fields checkout,name,state,ready,endpoints,log",
        ),
        ("skills/spring-clean/SKILL.md", "mxv clean --all --dry-run"),
        ("README.md", "mxv archive --workspace NAME"),
        (
            "../../README.md",
            "mxv reclaim --need memory=2GiB --dry-run",
        ),
    ] {
        let lines = in_markdown(&fs::read_to_string(mxv_dir().join(file)).unwrap());

        check(file, &lines);
        assert!(lines.iter().any(|line| line == shown), "{file}: {lines:?}");
    }
}

#[test]
fn mxv_accepts_each_command_line_and_example_that_its_help_shows() {
    fn collect(cmd: &clap::Command, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        out.push(path.clone());
        for sub in cmd.get_subcommands() {
            if sub.get_name() == "help" {
                continue;
            }
            path.push(sub.get_name().to_owned());
            collect(sub, path, out);
            path.pop();
        }
    }
    let mut paths = Vec::new();
    collect(&Cli::command(), &mut Vec::new(), &mut paths);
    let mut examples = 0;
    for path in paths {
        for flag in ["-h", "--help"] {
            let mut words = vec!["mxv".to_owned()];
            words.extend(path.iter().cloned());
            words.push(flag.to_owned());
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let mut sink = Sink::new(&mut stdout, &mut stderr);
            let _ = crumbkit::try_parse_to::<Cli>(&mut sink, Cli::command(), &TOOL, words);
            let text = String::from_utf8_lossy(&stdout);
            examples += text.lines().filter(|line| *line == "Examples:").count();
            check(&format!("mxv {} {flag}", path.join(" ")), &in_help(&text));
        }
    }
    assert!(examples > 0, "no help page shows an example");
}

#[test]
fn mxv_accepts_each_command_line_of_a_workspaces_agents_md() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    repository(&root);
    Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(["new", "triage", "--repo", "app"])
        .current_dir(&root)
        .env_clear()
        .envs(GIT_ENV.iter().copied())
        .env("PATH", PATH)
        .env("HOME", root.join("home"))
        .env("MXV_ROOT", root.join("mxv"))
        .assert()
        .success();

    let lines = in_markdown(&fs::read_to_string(root.join("mxv/triage/AGENTS.md")).unwrap());

    assert!(
        lines.iter().any(|line| line == "mxv show triage"),
        "{lines:?}"
    );
    check("AGENTS.md", &lines);
}

#[test]
fn the_check_refuses_what_clap_accepts_and_mxv_does_not() {
    for (line, why) in [
        (
            "mxv status --long --json --fields checkout,name,state,ready,endpoints,log",
            "--fields prints only the fields it names, so it cannot be used with --long",
        ),
        ("mxv list --full", "it needs --json"),
        ("mxv remove --long --fields name", "required"),
        ("mxv status --colour", "--colour"),
        ("mxv statsu", "statsu"),
        ("mxv new NAME REPO", "github.com/acme/app"),
        ("mxv new NAME app --no-sweep", "app"),
    ] {
        let message = problem(line).unwrap_or_else(|| panic!("mxv accepts `{line}`"));
        assert!(message.contains(why), "`{line}`: {message}");
    }
    for line in [
        "mxv remove",
        "mxv remove --force",
        "mxv up [UNIT]...",
        "mxv exec UNIT",
        "mxv <command> --help",
        "mxv new NAME REPO... --no-sweep",
        "mxv new NAME REPO --dry-run",
    ] {
        assert_eq!(problem(line), None, "{line}");
    }
}

#[test]
fn the_check_finds_the_command_lines_of_each_form_of_text() {
    let markdown = "Run `mxv up\n[UNIT]...` or `mxv cd NAME && cd \"$(mxv cd NAME)\"`.\n\n\
                    ```sh\nmxv list  # list them\n```\n\n```text\nmxv prose\n```\n";
    assert_eq!(
        in_markdown(markdown),
        ["mxv up [UNIT]...", "mxv cd NAME", "mxv list"]
    );
    let help = "mxv finds it with `mxv list`.\n\nExamples:\n  mxv cd app\n          Print it\n\n\
                Columns:\n  mxv prose\n";
    assert_eq!(in_help(help), ["mxv list", "mxv cd app"]);
}
