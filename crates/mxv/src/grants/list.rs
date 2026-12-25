//! The result of `mxv grant`: the repositories that wait, or that it
//! granted, as a document and as text.

use std::fmt;

use schemars::JsonSchema;
use serde::Serialize;

use super::waiting::{Skipped, Waiting};
use super::{Selected, in_quotes, printable};
use crate::failures::shown;

/// What `mxv grant` printed: the repositories that wait, or that it
/// granted, and the workspaces it left out.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct GrantList {
    /// Whether the run wrote the grant of every listed repository. It is
    /// false for `--list`, which grants nothing, and when no repository
    /// waits, because the run then wrote nothing.
    pub(super) granted: bool,
    /// Each repository once, in name order.
    pub(super) repositories: Vec<RepositoryRow>,
    /// Each workspace left out, with why, such as a manifest that cannot
    /// be read.
    skipped: Vec<Skipped>,
    /// The command that grants the listed repositories.
    #[serde(skip)]
    command: String,
}

/// One repository that waits for a grant, or that the run granted.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RepositoryRow {
    /// The repository's name, such as its folder.
    repository: String,
    /// The repository's source directories.
    paths: Vec<String>,
    /// The workspaces of the repository that wait on it.
    workspaces: Vec<String>,
    /// One sentence for each unit that asks for more, in plain words.
    asks: Vec<String>,
    /// The lines that the text prints for the units.
    #[serde(skip)]
    lines: Vec<String>,
}

impl GrantList {
    /// Returns what `waiting` lists, and whether the run `granted` it.
    pub(super) fn new(waiting: Waiting, granted: bool, selected: &Selected) -> Self {
        Self {
            granted,
            repositories: waiting
                .repositories
                .into_iter()
                .map(|waits| RepositoryRow {
                    repository: waits.ask.repository().to_owned(),
                    paths: waits.ask.paths().iter().map(|path| shown(path)).collect(),
                    workspaces: waits.workspaces,
                    asks: waits.ask.growth().sentences(),
                    lines: waits.ask.growth().lines(),
                })
                .collect(),
            skipped: waiting.skipped,
            command: selected.command(),
        }
    }

    /// Writes the repositories and their units, as the listing prints them.
    /// Each repository's name and paths are padded to the longest, so the
    /// workspaces line up in one column.
    fn fmt_repositories(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let heads: Vec<String> = self
            .repositories
            .iter()
            .map(|row| {
                let paths: Vec<String> = row.paths.iter().map(in_quotes).collect();
                format!("{} ({})", in_quotes(&row.repository), paths.join(", "))
            })
            .collect();
        let width = heads
            .iter()
            .map(|head| head.chars().count())
            .max()
            .unwrap_or(0);
        for (row, head) in self.repositories.iter().zip(&heads) {
            let noun = if row.workspaces.len() == 1 {
                "workspace"
            } else {
                "workspaces"
            };
            writeln!(
                formatter,
                "  {head:<width$}  {noun} {}",
                row.workspaces.join(", ")
            )?;
            for line in &row.lines {
                writeln!(formatter, "  {}", printable(line))?;
            }
        }
        Ok(())
    }
}

/// Prints the repositories that wait, or what the run granted.
impl fmt::Display for GrantList {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for skipped in &self.skipped {
            writeln!(
                formatter,
                "Skipped {}: {}",
                printable(&skipped.workspace),
                printable(&skipped.reason)
            )?;
        }
        let count = self.repositories.len();
        match (self.granted, count) {
            (_, 0) => write!(formatter, "No repository waits for a person's grant."),
            (true, 1) => write!(
                formatter,
                "Granted 1 repository. `mxv up -w <name>` starts each of its workspaces without asking."
            ),
            (true, count) => write!(
                formatter,
                "Granted {count} repositories. `mxv up -w <name>` starts each workspace without asking."
            ),
            (false, count) => {
                let workspaces: usize = self
                    .repositories
                    .iter()
                    .map(|row| row.workspaces.len())
                    .sum();
                let (noun, verb) = if count == 1 {
                    ("repository", "waits")
                } else {
                    ("repositories", "wait")
                };
                let spaces = if workspaces == 1 {
                    "workspace"
                } else {
                    "workspaces"
                };
                writeln!(
                    formatter,
                    "{count} {noun} {verb} for a person's grant ({workspaces} {spaces}):\n"
                )?;
                self.fmt_repositories(formatter)?;
                write!(
                    formatter,
                    "\nA person grants them all at a terminal with: {}",
                    self.command
                )
            }
        }
    }
}
