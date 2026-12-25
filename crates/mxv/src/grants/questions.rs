//! The questions about permissions and secrets, each with its ending.

use std::path::PathBuf;

use multiverse::phase::Growth;
use multiverse::{
    AskedSecret, Manifest, PermissionAsk, SecretAsk, SecretSource, Unit, in_quotes, printable,
};

use super::and_list;
use super::waiting::Waiting;
use crate::archive::counted;
use crate::failures::shown;
use crate::question::ending::{self, Screen};

/// Returns the question that asks a person to grant `growth` to the
/// repository `repository` at `paths`: the repository, each unit and what
/// it asks for in plain words, and `Grant them?`, to which
/// [`crate::ask`] adds ` [y/N] `. It shows no hash.
pub(crate) fn question(
    screen: Screen,
    repository: &str,
    paths: &[PathBuf],
    growth: &Growth,
) -> String {
    let paths: Vec<String> = paths.iter().map(|path| in_quotes(&shown(path))).collect();
    let mut text = format!(
        "Repository {} ({}) asks for these permissions, which a yes grants in every workspace of the repository, later ones included:\n",
        in_quotes(repository),
        paths.join(", ")
    );
    for line in growth.lines() {
        text.push_str(&printable(&line));
        text.push('\n');
    }
    let units = Units::default().with(growth, "");
    text.push_str(&units.ending(screen, "Grant them?"));
    text
}

/// The units of a question about permissions, as its ending names them.
#[derive(Default)]
struct Units {
    /// Those that would run outside the sandbox.
    outside: Vec<String>,
    /// The others.
    inside: Vec<String>,
}

impl Units {
    /// Returns these units with those of `growth`, each with `of` after its
    /// name.
    fn with(mut self, growth: &Growth, of: &str) -> Self {
        for (unit, _) in growth.apps() {
            if growth.unsandboxed_apps().any(|outside| outside == unit) {
                self.outside
                    .push(format!("{unit}{of}, outside the sandbox"));
            } else {
                self.inside.push(format!("{unit}{of}, in the sandbox"));
            }
        }
        self
    }

    /// Returns the ending of the question at `screen`, which asks with `asks`:
    /// the units outside the sandbox before the others, and their number. It
    /// is `asks` alone when no unit would run outside the sandbox.
    fn ending(self, screen: Screen, asks: &str) -> String {
        let outside = self.outside.len();
        if outside == 0 {
            return asks.to_owned();
        }
        let mut entries = self.outside;
        entries.extend(self.inside);
        let total = entries.len();
        let last = format!(
            "{outside} of {} would run outside the sandbox.\n{asks}",
            counted(total, "unit", "units")
        );
        let rest = |left: usize| {
            let named = total.saturating_sub(left);
            format!(
                "and {left} more, {} of them outside the sandbox, which the list above names",
                outside.saturating_sub(named)
            )
        };
        ending::ending(screen, &entries, rest, &last)
    }
}

/// Returns the paths of `ask`, each as [`printable`] shows it, joined by
/// commas.
fn paths_of(ask: &PermissionAsk) -> String {
    ask.paths()
        .iter()
        .map(|path| in_quotes(&shown(path)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns the question that asks a person to grant everything that
/// `waiting` lists: each workspace left out, then each repository with its
/// paths and workspaces and what each unit asks for in plain words, how
/// many units would run outside the sandbox, and `Grant all of them?`, to
/// which [`crate::ask`] adds ` [y/N] `. It shows no hash.
pub(super) fn batch_question(screen: Screen, waiting: &Waiting) -> String {
    let mut text = String::new();
    for skipped in &waiting.skipped {
        text.push_str(&format!(
            "Skipped {}: {}\n",
            printable(&skipped.workspace),
            printable(&skipped.reason)
        ));
    }
    match waiting.repositories.len() {
        1 => text.push_str("This repository asks for these permissions, which a yes grants in every workspace of the repository, later ones included:\n\n"),
        count => text.push_str(&format!(
            "These {count} repositories ask for these permissions, which a yes grants in every workspace of each repository, later ones included:\n\n"
        )),
    }
    let mut units = Units::default();
    for waits in &waiting.repositories {
        text.push_str(&format!(
            "  {} ({}), for {}\n",
            in_quotes(waits.ask.repository()),
            paths_of(&waits.ask),
            and_list(&waits.workspaces)
        ));
        for line in waits.ask.growth().lines() {
            text.push_str(&format!("  {}\n", printable(&line)));
        }
        let repository = ending::brief(waits.ask.repository());
        units = units.with(waits.ask.growth(), &format!(" of {repository}"));
    }
    text.push('\n');
    text.push_str(&units.ending(screen, "Grant all of them?"));
    text
}

/// Reports whether `manifest` runs the process `unit` outside the sandbox.
fn runs_outside(manifest: &Manifest, unit: &str) -> bool {
    matches!(manifest.unit(unit), Some(Unit::Process(process)) if process.permissions.is_none())
}

/// Returns the question, which names no value, that asks a person to let mxv
/// read the secrets that `ask` names: the repository, then each secret's unit,
/// variable, source and file, then `Grant them?`, to which [`crate::ask`]
/// adds ` [y/N] `. [`printable`] escapes all but the unit and the variable,
/// which are validated names. The ending names the units that `manifest` runs
/// outside the sandbox before the others.
pub(crate) fn secret_question(screen: Screen, ask: &SecretAsk, manifest: &Manifest) -> String {
    let paths: Vec<String> = ask
        .paths()
        .iter()
        .map(|path| in_quotes(&shown(path)))
        .collect();
    let mut text = format!(
        "Repository {} ({}) asks mxv to read these secrets, which a yes allows in every workspace of the repository, later ones included:\n",
        in_quotes(ask.repository()),
        paths.join(", ")
    );
    for AskedSecret {
        unit,
        variable,
        source,
        file,
        ..
    } in ask.secrets()
    {
        text.push_str(&format!(
            "  {unit} reads {variable} from {}, as {} says\n",
            printable(&source.granted_words()),
            in_quotes(&shown(file))
        ));
    }
    let (mut entries, mut inside) = (Vec::new(), Vec::new());
    for AskedSecret { unit, source, .. } in ask.secrets() {
        let read = match (source, source.reference()) {
            (SecretSource::Reference { .. }, Some(reference)) => {
                format!("{} in {}", ending::brief(&reference), source.store())
            }
            // The words of any other source hold only narrow names.
            _ => source.granted_words(),
        };
        if runs_outside(manifest, unit) {
            entries.push(format!("{unit}, outside the sandbox, reads {read}"));
        } else {
            inside.push(format!("{unit} reads {read}"));
        }
    }
    entries.extend(inside);
    let last = format!(
        "A yes lets mxv read {}.\nGrant them?",
        counted(entries.len(), "secret", "secrets")
    );
    let rest = |left| format!("and {left} more, which the list above names");
    text.push_str(&ending::ending(screen, &entries, rest, &last));
    text
}
