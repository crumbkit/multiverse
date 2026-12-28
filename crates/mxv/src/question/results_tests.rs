//! The check that an agent can run each command of a result without losing
//! work, with the rules of safe_tests.rs.
//!
//! [`check_steps`] reads the next steps of a listing, and [`check_text`] the
//! commands that a text names. The tests of each module that prints one call
//! them for each state that changes what it prints. A command stands between
//! backticks, and [`crate::calls`] renders it, so a last test reads the
//! sources for a command of mxv that a text holds as prose.

#![expect(
    clippy::disallowed_methods,
    reason = "a test reads the sources of the crate"
)]

use std::path::{Path, PathBuf};

use clap::{CommandFactory as _, Parser as _};
use crumbkit::Recovery;

use super::safe_tests::{
    ASKS, Place, commands, faults_of_steps, is_command, is_dry, matches, orders, own,
    quoted_commands, sentences, unsafe_line, unsaid, without_values,
};
use super::steps_tests::split;
use crate::cli::Cli;
use crate::next::Next;

/// Asserts that an agent can take each of `steps`, those of one state, without
/// losing work, and that a person's step comes after another one and says what
/// goes.
pub(crate) fn check_steps(steps: &[Next]) {
    let mut found = Vec::new();
    for (index, Next { about, step }) in steps.iter().enumerate() {
        if *step == Recovery::Retry {
            found.push(format!("a result repeats no command: {about}"));
            continue;
        }
        let faults = faults_of_steps(about, vec![step.clone()], "");
        found.extend(
            faults
                .into_iter()
                .filter(|fault| index == 0 || !fault.starts_with("the first step is for a person")),
        );
    }
    assert!(found.is_empty(), "{found:#?}\n{steps:#?}");
}

/// Asserts that `text`, which a result or a warning prints, names no command
/// that can lose work but as a person's, after one that loses nothing, with
/// what goes.
pub(crate) fn check_text(text: &str) {
    let faults = text_faults(text);
    assert!(faults.is_empty(), "{faults:#?}\n{text}");
}

/// Returns the texts between backticks of `clause` that are commands.
fn between(clause: &str) -> Vec<&str> {
    let parts: Vec<&str> = clause.split('`').collect();
    let odd = parts.iter().enumerate().skip(1).step_by(2);
    odd.filter(|(at, part)| is_command(parts[at - 1], part))
        .map(|(_, part)| *part)
        .collect()
}

/// Returns each fault of `text`, as [`check_text`] reads it.
fn text_faults(text: &str) -> Vec<String> {
    let mut faults = quoted_commands(text);
    let text = &without_values(text);
    // A dry run prints its own text, so the reader has seen what goes.
    let mut looked = text.contains("this dry run lists");
    for clause in text.lines().flat_map(sentences) {
        let own = own(clause);
        faults.extend(orders(own, &commands(own, text).1));
        for line in between(own) {
            // A text names a command to run, or the one that it tells about.
            let step = unsafe_line(Place::Step, line, text);
            if step.is_some() && unsafe_line(Place::Words, line, text).is_some() {
                faults.extend(step);
            }
            faults.extend(unsaid(line, text, text));
            looked = true;
        }
        let person = &clause[own.len()..];
        for line in between(person) {
            if line.contains("--yes") {
                faults.push(format!("a person's command has --yes: `{line}`"));
            }
            if !person.contains("because the command") {
                faults.push(format!(
                    "a person's command does not say what goes: `{line}`"
                ));
            }
            let asks = ASKS.iter().any(|pattern| matches(pattern, line));
            let own = line.starts_with("mxv ") || line.starts_with("git ");
            if own && !looked && !asks && !is_dry(line) {
                faults.push(format!("the first command is for a person: `{line}`"));
            }
            if !text.contains("this dry run lists") {
                faults.extend(unsaid(line, text, text));
            }
        }
    }
    for line in text.split('`').skip(1).step_by(2) {
        // A command of mxv is one that its parser takes.
        if line.starts_with("mxv ")
            && line.split(' ').count() > 2
            && let Err(error) = Cli::try_parse_from(split(line))
        {
            faults.push(format!("`{line}` does not parse: {error}"));
        }
    }
    faults
}

#[test]
fn the_check_finds_a_command_of_a_text_that_can_lose_work() {
    for text in [
        "`mxv remove own --delete-unmerged --yes` deletes it.",
        "`git -C /r branch -D own` deletes it.",
        "Nothing is deleted. `mxv repair --orphans --delete-aside` deletes these paths.",
        "only the manifest declares it; `mxv clean own --yes --disposable` deletes it",
        // A person's command says what goes, and is not the first one.
        "`mxv list` shows it. Let a person run `mxv clean own --disposable`.",
        "Let a person run `mxv clean own`, because the command deletes all of it.",
        "`mxv list` shows it; let a person run `mxv clean own --yes`, because the command deletes it",
        // A restore, a repair and a restart say what they do.
        "run `mxv restore own`",
        "`mxv repair own` repairs the records",
        "`mxv restart --workspace own` gives it the current variables.",
        "`mxv archive -w` finishes it",
        "run \"mxv remove own\"",
        "delete the directory",
        "`mxv archive own` finishes it",
    ] {
        assert!(!text_faults(text).is_empty(), "{text}");
    }
    for text in [
        "`mxv restore own` brings it back.",
        "`mxv repair own` moves it aside",
        "`mxv clean own --dry-run` names what goes; let a person run `mxv clean own`, because the command deletes all of it",
        "mxv deleted the branch \"own`rm -rf`\".",
    ] {
        assert!(
            text_faults(text).is_empty(),
            "{text}: {:?}",
            text_faults(text)
        );
    }
}

/// A text of the sources that names a command of mxv as prose.
struct Prose {
    /// The file, below `src/`.
    file: &'static str,
    /// The words around the command.
    says: &'static str,
    /// Why no call renders the command.
    _why: &'static str,
}

const fn prose(file: &'static str, says: &'static str, why: &'static str) -> Prose {
    Prose {
        file,
        says,
        _why: why,
    }
}

/// The words say what a command does or did, and give no next step.
const TELLS: &str = "it tells what the command does or did, and gives no next step";
/// The text belongs to a question.
const ASKED: &str = "it is a question, whose words this check leaves";
/// The text belongs to a grant.
const GRANTS: &str = "it is the text of a grant, which this check leaves";
/// The text belongs to a failure.
const FAILS: &str = "it is a message of a failure, which safe_tests.rs reads";

/// Every text that names a command of mxv as prose.
const WRITTEN: &[Prose] = &[
    prose("archive/remove.rs", "`mxv restore` cannot bring", ASKED),
    prose(
        "clean/archiving.rs",
        "Archive {}? `mxv restore NAME`",
        ASKED,
    ),
    prose("clean/archiving/plan.rs", "as mxv sweep does", TELLS),
    prose(
        "clean/archiving/plan.rs",
        "so mxv clean never archives it",
        TELLS,
    ),
    prose(
        "clean/expiry/words.rs",
        "mxv clean --expire --dry-run lists it",
        TELLS,
    ),
    prose(
        "clean/expiry/words.rs",
        "mxv clean --expire --dry-run lists them",
        TELLS,
    ),
    prose("clean/expiry/words.rs", "`mxv restore` cannot bring", ASKED),
    prose("clean/repair.rs", "Finish the archives that stopped", ASKED),
    prose("clean/repair.rs", "mxv clean leaves {}", TELLS),
    prose("exec.rs", "mxv exec hands the terminal", FAILS),
    prose("exec.rs", "mxv exec", TELLS),
    prose("failures/message.rs", "an earlier `mxv add`", FAILS),
    prose("failures/message.rs", "mxv new did not finish", FAILS),
    prose("failures/message.rs", "mxv needs an absolute path", FAILS),
    prose("formats.rs", "how mxv cleans, archives, reclaims", TELLS),
    prose("grants.rs", "mxv grant", GRANTS),
    prose("grants/list.rs", "mxv up", GRANTS),
    prose("grants/revoke.rs", "mxv up", GRANTS),
    prose("grants/waiting.rs", "mxv up", GRANTS),
    prose("lib.rs", "runs mxv list", TELLS),
    prose("next.rs", "mxv new did not finish", TELLS),
    prose("next.rs", "mxv reclaim stopped units", TELLS),
    prose(
        "preflight/approval.rs",
        "another `mxv preflight` holds",
        FAILS,
    ),
    prose("processes/down.rs", "mxv new did not finish", TELLS),
    prose("processes/up.rs", "`mxv reclaim` stopped is refused", TELLS),
    prose("proxy/install.rs", "`mxv up` serves each route", TELLS),
    prose("reclaim/idle.rs", "mxv unpin lets reclaim stop it", TELLS),
    prose("reclaim.rs", "the idle age of mxv clean", TELLS),
    prose("reclaim/pin.rs", "so mxv reclaim", TELLS),
    prose("repair/orphans.rs", "that mxv repair moved aside", TELLS),
    prose("repair/result.rs", "mxv repair changed nothing", TELLS),
    prose("rows.rs", "mxv new did not finish it", TELLS),
    prose("rows/status.rs", "mxv reclaim stopped {}", TELLS),
    prose("rows/status.rs", "so mxv reclaim never stops it", TELLS),
    prose("run.rs", "mxv run hands the terminal", FAILS),
    prose("run.rs", "mxv run --no-services", TELLS),
    prose("run/failure.rs", "mxv run hands the terminal", FAILS),
    prose("run_failures/message.rs", "`mxv down`", FAILS),
    prose("run_failures/message.rs", "`mxv up` stopped", FAILS),
    prose("sweep.rs", "`mxv new` names it", TELLS),
    prose("sweep/row.rs", "mxv new leaves {them}", TELLS),
    prose("verbs/list.rs", "`mxv up` fails with", TELLS),
];

/// Returns each source of the crate below `dir` that is no test.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() {
            found.extend(sources(&path));
        } else if name.ends_with(".rs") && !name.contains("tests") && name != "testing.rs" {
            found.push(path);
        }
    }
    found.sort();
    found
}

#[test]
fn no_text_writes_a_next_command_as_prose() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let verbs: Vec<String> = Cli::command()
        .get_subcommands()
        .map(|verb| format!("mxv {}", verb.get_name()))
        .collect();
    let (mut found, mut unused) = (Vec::new(), vec![true; WRITTEN.len()]);
    for path in sources(&root) {
        let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
        // The help pages describe the commands, and `next` alone makes the
        // steps of a listing.
        let help = ["cli/help.rs", "environment/variables.rs"].contains(&file);
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let code = line.trim_start();
            if code.starts_with("//") || code.starts_with("reason = ") {
                continue;
            }
            if code.contains("Step::new(") && file != "next.rs" {
                found.push(format!("{file} makes a step that no check reads: {code}"));
            }
            let named = verbs.iter().any(|verb| {
                let at = code.find(verb.as_str());
                let after = at.and_then(|at| code[at + verb.len()..].chars().next());
                at.is_some() && !after.is_some_and(|after| after.is_alphanumeric() || after == '-')
            });
            if !named || help {
                continue;
            }
            let listed = (0..WRITTEN.len())
                .find(|at| WRITTEN[*at].file == file && code.contains(WRITTEN[*at].says));
            match listed {
                Some(at) => unused[at] = false,
                None => found.push(format!("{file} writes a command as prose: {code}")),
            }
        }
    }
    let left = unused.iter().zip(WRITTEN).filter(|(unused, _)| **unused);
    found.extend(left.map(|(_, prose)| format!("{} holds no {:?}", prose.file, prose.says)));
    assert!(found.is_empty(), "{found:#?}");
}
