//! The mistakes of a manifest that mxv accepts with a warning, because the
//! text can be what its writer meant or because no app needs it: a
//! `{port.<name>}` or a `$NAME` that reaches a program as text, a route
//! that no unit can serve, and a `[workspace]` table that `mxv new --from`
//! refuses.
//!
//! A message quotes the placeholder or the variable and never the rest of
//! the word that holds it, because a word can hold a secret.

use std::collections::BTreeSet;
use std::path::Path;

use super::process::port_placeholder;
use super::raw::{RawContainer, RawManifest};
use super::workspace_table;
use super::{Errors, MANIFEST_FILE, Manifest, Process};
use crate::host::ManifestNames;
use crate::name::{is_quotable, quoted};
use crate::phase_plan::provided::unit_ports;

mod received;
#[cfg(test)]
mod tests;
mod words;

use received::receives;
use words::{named_ports, script_at, shell_at};

/// What a [`Mistake`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MistakeKind {
    /// A word of a process's `argv` or `build`, or a value of a container's
    /// `env`, holds `{port.<name>}` for a declared port. mxv replaces it
    /// only in a process's `env`.
    PortPlaceholder,
    /// A word of a process's `argv` is `$NAME` for a variable that the
    /// process receives, and no shell reads it.
    VariableWord,
    /// A name in `routes` is a port that no unit listens on, publishes or
    /// receives.
    UnservedRoute,
    /// The `[workspace]` table has a shape that `mxv new --from` refuses.
    WorkspaceTable,
}

/// A mistake of a manifest that mxv accepts with a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Mistake {
    /// What the mistake is about.
    pub kind: MistakeKind,
    /// The line, counted from 1, of the mistake, or `None` when it has none.
    pub line: Option<usize>,
    /// What does not work, why, and what to write instead, in a sentence.
    pub message: String,
}

/// Returns the mistakes that mxv accepts in the manifest `text`, in the
/// order of their lines. `manifest` is what [`Manifest::read`] made of
/// `text`, and `checkout` the directory that its paths are relative to,
/// whose starmap files say which variables a process receives. A text that
/// is no manifest has none, because the read refuses it first.
#[must_use]
pub fn mistakes(text: &str, manifest: &Manifest, checkout: &Path) -> Vec<Mistake> {
    let errors = Errors {
        path: Path::new(MANIFEST_FILE),
        text,
        names: &ManifestNames::MXV,
    };
    let Ok(raw) = toml::from_str::<RawManifest>(text) else {
        return Vec::new();
    };
    let mut found: Vec<Mistake> = workspace_table::mistake(&errors).into_iter().collect();
    found.extend(unserved_routes(manifest).map(|route| {
        Mistake {
            kind: MistakeKind::UnservedRoute,
            line: raw
                .routes
                .iter()
                .find(|named| named.get_ref() == route)
                .map(|named| errors.line(&named.span())),
            message: unserved_message(route),
        }
    }));
    found.extend(unread_words(&errors, &raw, manifest, Some(checkout)));
    found.sort_by_key(|mistake| mistake.line);
    found
}

/// Returns each `{port.<name>}` and `$NAME` of `raw` that reaches a program
/// as text although `manifest`, which `raw` became, declares the port or
/// gives the process the variable, in the order of their lines. `checkout`
/// is as [`mistakes`] takes it, or `None` for a manifest parsed alone.
pub(super) fn unread_words(
    errors: &Errors<'_>,
    raw: &RawManifest,
    manifest: &Manifest,
    checkout: Option<&Path>,
) -> Vec<Mistake> {
    let mut found = Vec::new();
    for (name, raw_process) in &raw.processes {
        let unit = name.get_ref();
        let Some(process) = manifest.processes.get(unit.as_str()) else {
            continue;
        };
        let build = raw_process.build.as_ref().map(|build| ("build", build));
        for (key, words) in [("argv", &raw_process.argv)].into_iter().chain(build) {
            let line = Some(errors.line(&words.span()));
            found.extend(
                ports_in(words.get_ref(), &manifest.ports)
                    .into_iter()
                    .map(|port| Mistake {
                        kind: MistakeKind::PortPlaceholder,
                        line,
                        message: placeholder_message(unit, key, port, process),
                    }),
            );
        }
        let argv = raw_process.argv.get_ref();
        let line = Some(errors.line(&raw_process.argv.span()));
        let read = shell_at(argv).unwrap_or(argv.len());
        let variables: BTreeSet<&str> = argv
            .iter()
            .take(read)
            .filter_map(|word| word.strip_prefix('$'))
            .filter(|variable| phase::is_variable_name(variable))
            .collect();
        found.extend(
            variables
                .into_iter()
                .filter(|variable| receives(manifest, unit, process, checkout, variable))
                .map(|variable| Mistake {
                    kind: MistakeKind::VariableWord,
                    line,
                    message: variable_message(unit, variable),
                }),
        );
    }
    for (name, container) in &raw.containers {
        for (variable, value) in &container.env {
            let ports: BTreeSet<&str> = named_ports(value, &manifest.ports).collect();
            found.extend(ports.into_iter().map(|port| Mistake {
                kind: MistakeKind::PortPlaceholder,
                line: Some(errors.line(&variable.span())),
                message: container_message(name.get_ref(), variable.get_ref(), port, container),
            }));
        }
    }
    found.sort_by_key(|mistake| mistake.line);
    found
}

/// Returns the ports of `ports` that the words `words` name in a
/// placeholder, once each. The script of a shell's `-c` is left out,
/// because a script can hold any text.
fn ports_in<'a>(words: &'a [String], ports: &[String]) -> BTreeSet<&'a str> {
    let script = script_at(words);
    words
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != script)
        .flat_map(|(_, word)| named_ports(word, ports))
        .collect()
}

/// Returns each route of `manifest` whose port no unit listens on,
/// publishes or receives.
fn unserved_routes(manifest: &Manifest) -> impl Iterator<Item = &String> {
    let units = manifest.processes.keys().chain(manifest.containers.keys());
    let used: BTreeSet<&str> = units
        .filter_map(|name| manifest.unit(name.as_str()))
        .flat_map(unit_ports)
        .collect();
    manifest
        .routes
        .iter()
        .filter(move |route| !used.contains(route.as_str()))
}

impl Manifest {
    /// Adds a warning for each route that no unit can serve. Only the
    /// manifest that a workspace runs gets it, because the workspace
    /// manifest may serve a port that a checkout's own file declares.
    pub(crate) fn warn_unserved_routes(&mut self) {
        let warnings: Vec<String> = unserved_routes(self)
            .map(|route| unserved_message(route))
            .collect();
        self.warnings.extend(warnings);
    }
}

/// Returns the sentence of the route `route` that no unit can serve.
fn unserved_message(route: &str) -> String {
    let route = quoted(route);
    format!(
        "the route {route} leads to no unit, because no process or container of the manifest listens on, publishes or receives the port {route}; name the port in the `listen` of the process or the `ports` of the container that serves it, or take it out of `routes`"
    )
}

/// Returns the sentence of the placeholder of `port` in the command under
/// `key` of `process`, which is named `unit`.
fn placeholder_message(unit: &str, key: &str, port: &str, process: &Process) -> String {
    let held = process
        .ports
        .iter()
        .find(|(_, received)| *received == port)
        .map(|(variable, _)| variable.clone());
    let (add, variable) = match held {
        Some(variable) if is_quotable(&variable) => (String::new(), variable),
        _ if is_quotable(port) => {
            let variable = format!("PORT_{}", port.to_ascii_uppercase().replace('-', "_"));
            (
                format!("add `{variable} = \"{port}\"` to the `ports` of the process and "),
                variable,
            )
        }
        _ => (
            "give the process a variable for the port in its `ports` and ".to_owned(),
            "PORT".to_owned(),
        ),
    };
    let holds = if add.is_empty() {
        ", which holds the port"
    } else {
        ""
    };
    format!(
        "the `{key}` of the process {} holds {}, which the program receives as that text, because mxv replaces a port placeholder only in the `env` of a process; {add}let a shell read the variable `{variable}`{holds}, such as {}",
        quoted(unit),
        port_placeholder(port),
        shell_example(key, &variable)
    )
}

/// Returns the sentence of the word `$<variable>` in the `argv` of the
/// process `unit`.
fn variable_message(unit: &str, variable: &str) -> String {
    let (word, example) = if is_quotable(variable) {
        (format!("`${variable}`"), variable)
    } else {
        ("`$<NAME>`".to_owned(), "NAME")
    };
    format!(
        "the `argv` of the process {} holds the word {word}, which the program receives as that text, because no shell reads `argv`; let a shell read it, such as {}, or let the program read the variable {} itself",
        quoted(unit),
        shell_example("argv", example),
        quoted(variable)
    )
}

/// Returns a command under `key` whose shell reads the variable `variable`.
fn shell_example(key: &str, variable: &str) -> String {
    format!(r#"`{key} = ["sh", "-c", "exec <program> \"${variable}\""]`"#)
}

/// Returns the sentence of the placeholder of `port` in the variable
/// `variable` of `container`, which is named `unit`.
fn container_message(unit: &str, variable: &str, port: &str, container: &RawContainer) -> String {
    // The manifest has parsed, so each key is a port number.
    let own = container
        .ports
        .iter()
        .find(|(_, published)| published.get_ref() == port)
        .map(|(number, _)| number.get_ref());
    let instead = own.map_or_else(
        || "a container cannot receive a host port, so run the program that needs it as a process".to_owned(),
        |number| format!("write `{number}`, the port inside the container, or, for the host port, run the program that needs it as a process"),
    );
    format!(
        "the variable {} of the container {} holds {}, which the container receives as that text, because mxv replaces a port placeholder only in the `env` of a process; {instead}",
        quoted(variable),
        quoted(unit),
        port_placeholder(port)
    )
}
