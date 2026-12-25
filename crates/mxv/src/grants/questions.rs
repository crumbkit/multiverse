//! The question that `mxv up` and `mxv restart` ask about one set of
//! repositories, and the one that `mxv grant` asks about many.

use std::path::PathBuf;

use multiverse::{in_quotes, printable};

use super::and_list;
use super::entries::Entries;
use super::units::Units;
use super::waiting::Waiting;
use super::waits::{Asked, Waits};
use crate::failures::shown;
use crate::question::ending::{self, Screen};

/// Returns `paths`, each in quotation marks, joined by commas.
fn listed(paths: &[PathBuf]) -> String {
    let paths: Vec<String> = paths.iter().map(|path| in_quotes(&shown(path))).collect();
    paths.join(", ")
}

/// Returns the question that asks a person to grant what the units of `waits`
/// ask for: the repositories, each permission and each secret in plain words,
/// the units in short, and `Grant them?`, to which [`crate::ask`] adds
/// ` [y/N] `. It names no value and shows no hash.
pub(crate) fn question(screen: Screen, waits: &Waits) -> String {
    let mut text = format!(
        "Repository {} ({}) asks for these {}, which a yes grants in every workspace of the repository, later ones included:\n",
        in_quotes(waits.repository()),
        listed(waits.paths()),
        waits.asked().words()
    );
    let entries = Entries::of(std::slice::from_ref(waits));
    for line in entries.lines.iter().flatten() {
        text.push_str(line);
        text.push('\n');
    }
    let units = Units::default().with(waits, "");
    text.push_str(&units.ending(screen, entries.secrets, "Grant them?"));
    text
}

/// Returns the question that asks a person to grant everything that
/// `waiting` lists: each workspace left out, then each repository with its
/// paths and workspaces and what each unit asks for in plain words, the units
/// in short with those outside the sandbox first, and `Grant all of them?`, to
/// which [`crate::ask`] adds ` [y/N] `. It names no value and shows no hash.
pub(super) fn batch_question(screen: Screen, waiting: &Waiting) -> String {
    let mut text = String::new();
    for skipped in &waiting.skipped {
        text.push_str(&format!(
            "Skipped {}: {}\n",
            printable(&skipped.workspace),
            printable(&skipped.reason)
        ));
    }
    let asked = Asked::of(&waiting.repositories).map_or("permissions", Asked::words);
    match waiting.repositories.len() {
        1 => text.push_str(&format!(
            "This repository asks for these {asked}, which a yes grants in every workspace of the repository, later ones included:\n\n"
        )),
        count => text.push_str(&format!(
            "These {count} repositories ask for these {asked}, which a yes grants in every workspace of each repository, later ones included:\n\n"
        )),
    }
    let entries = Entries::of(&waiting.repositories);
    let mut units = Units::default();
    for (waits, lines) in waiting.repositories.iter().zip(&entries.lines) {
        text.push_str(&format!(
            "  {} ({}), for {}\n",
            in_quotes(waits.repository()),
            listed(waits.paths()),
            and_list(&waits.workspaces)
        ));
        for line in lines {
            text.push_str(&format!("  {line}\n"));
        }
        let repository = ending::brief(waits.repository());
        units = units.with(waits, &format!(" of {repository}"));
    }
    text.push('\n');
    text.push_str(&units.ending(screen, entries.secrets, "Grant all of them?"));
    text
}
