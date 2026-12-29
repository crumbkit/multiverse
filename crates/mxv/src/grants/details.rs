//! Every detail of what a repository waits for and of its routine
//! access: what `d` prints at a question, what a question longer than a screen
//! prints first, and what `mxv grant --list --verbose` prints.

use std::path::PathBuf;

use multiverse::{AskedSecret, GrantRepository, Routine, in_quotes, printable};

use super::entries::EVERY_RUN;
use super::waits::{Entry, Waits};
use super::{and_list, workspaces_noun};
use crate::failures::shown;

/// Returns `paths`, each in quotation marks, joined by commas.
pub(super) fn listed(paths: &[PathBuf]) -> String {
    let paths: Vec<String> = paths.iter().map(|path| in_quotes(&shown(path))).collect();
    paths.join(", ")
}

/// Returns the details of each of `repositories`, with an empty line between two.
pub(super) fn of_all(repositories: &[Waits]) -> String {
    let blocks: Vec<String> = repositories
        .iter()
        .map(|waits| {
            block(
                waits.grants(),
                &waits.workspaces,
                Some(waits),
                waits.routine(),
            )
        })
        .collect();
    blocks.join("\n\n")
}

/// Returns the details of one repository, whose `workspaces` it names, or of a
/// workspace: what it `waits` for, if anything, and its `routine` access. It
/// names no value and shows no hash.
pub(super) fn block(
    repository: &GrantRepository,
    workspaces: &[String],
    waits: Option<&Waits>,
    routine: &Routine,
) -> String {
    let name = in_quotes(repository.repository());
    let mut lines = vec![if repository.is_workspace() {
        format!("Workspace {name}, for what belongs to no repository")
    } else {
        format!(
            "Repository {name} ({}), {} {}",
            listed(repository.paths()),
            workspaces_noun(workspaces.len()),
            and_list(workspaces)
        )
    }];
    if let Some(waits) = waits {
        lines.push(String::new());
        lines.push("Needs your yes:".to_owned());
        for entry in waits.outside_first() {
            lines.extend(asked(waits, &entry));
        }
    }
    if routine.count() > 0 {
        lines.push(String::new());
        lines.push("Routine, needs no yes:".to_owned());
        for (unit, words) in routine.units() {
            lines.push(format!("  {unit}:"));
            lines.extend(words.iter().map(|words| format!("    {words}")));
        }
    }
    lines.join("\n")
}

/// Returns the lines of `entry`, one unit or task of `waits`: its heading and
/// everything that a yes lets it do.
fn asked(waits: &Waits, entry: &Entry) -> Vec<String> {
    let unit = waits
        .asked_units()
        .into_iter()
        .find(|unit| entry.consumer.is_unit(&unit.unit));
    // The first line of a unit that leaves the sandbox says so itself.
    let mark = if entry.outside && !entry.leaves {
        ", outside the sandbox"
    } else {
        ""
    };
    let state = match &unit {
        _ if entry.consumer.task().is_some() => "",
        Some(unit) if unit.new => ", nothing granted before",
        _ => ", more than it was granted",
    };
    let mut lines = vec![format!("  {}{mark}{state}:", entry.consumer)];
    if entry.leaves {
        lines
            .push("    run outside the sandbox, with everything your account can reach".to_owned());
    }
    if let Some(unit) = &unit {
        let writes = unit.writes.iter();
        lines.extend(
            writes.map(|write| format!("    write to {} in its checkout", in_quotes(&write.path))),
        );
        let received = waits.received(unit).into_iter();
        lines.extend(received.map(|name| format!("    receive the secret {name}")));
    }
    for asked in waits.secrets() {
        if asked.consumer.same_entry(&entry.consumer) {
            lines.extend(read(asked));
        }
    }
    if entry.consumer.task().is_some() {
        lines.push(format!("    {EVERY_RUN}"));
    }
    lines
}

/// Returns the two lines of the secret `asked`, which name no value: where it
/// comes from, and the file that says so.
fn read(asked: &AskedSecret) -> [String; 2] {
    let without = if asked.required {
        ""
    } else if asked.consumer.task().is_some() {
        "; it runs without it"
    } else {
        "; it starts without it"
    };
    [
        format!(
            "    read {} from {}, as",
            asked.variable,
            printable(&asked.source.granted_words())
        ),
        format!("      {} says{without}", in_quotes(&shown(&asked.file))),
    ]
}
