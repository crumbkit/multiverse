//! Every detail of what a repository waits for: what `d` prints at a question,
//! what a question longer than a screen prints first, and what `mxv grant
//! --list --verbose` prints.

use std::path::PathBuf;

use multiverse::{AskedSecret, Consumer, GrantRepository, in_quotes, printable};

use super::entries::EVERY_RUN;
use super::waits::Waits;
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
        .map(|waits| block(waits.grants(), &waits.workspaces, waits))
        .collect();
    blocks.join("\n\n")
}

/// Returns the details of one repository, whose `workspaces` it names, or of a
/// workspace: what it `waits` for. It names no value and shows no hash.
pub(super) fn block(repository: &GrantRepository, workspaces: &[String], waits: &Waits) -> String {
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
    lines.push(String::new());
    lines.push("Needs your yes:".to_owned());
    for consumer in waits.consumers() {
        lines.extend(asked(waits, &consumer));
    }
    lines.join("\n")
}

/// Returns the lines of `consumer`, one unit or task of `waits`: its heading
/// and every secret that a yes lets mxv read for it.
fn asked(waits: &Waits, consumer: &Consumer) -> Vec<String> {
    let mut lines = vec![format!("  {consumer}:")];
    for asked in waits.secrets() {
        if asked.consumer.same_entry(consumer) {
            lines.extend(read(asked));
        }
    }
    if consumer.task().is_some() {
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
