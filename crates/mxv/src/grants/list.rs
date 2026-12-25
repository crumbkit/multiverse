//! The result of `mxv grant`: the repositories that wait, or that it
//! granted, as a document and as text.

use std::fmt;

use multiverse::AskedSecret;
use multiverse::phase::Growth;
use schemars::JsonSchema;
use serde::Serialize;

use super::entries::Entries;
use super::waiting::{Skipped, Waiting};
use super::{Selected, in_quotes, printable};
use crate::archive::counted;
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
    /// be read, and each task left out alone.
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
    /// One sentence for each unit that asks for more permissions, in plain
    /// words. It is empty for a repository that waits only for secrets.
    asks: Vec<String>,
    /// Each secret that a unit or a task reads and no person approved.
    secrets: Vec<SecretRow>,
    /// The lines that the text prints for the units.
    #[serde(skip)]
    lines: Vec<String>,
}

/// One secret that no person approved, or that the run granted. It holds no
/// value.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct SecretRow {
    /// The unit that reads it. A row has this field or `task`.
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<String>,
    /// The task of `mxv run` that reads it, whose approval covers every run of
    /// it, by anyone in the workspace and with any arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    /// The folder of the checkout that declares the task, or null for the
    /// workspace manifest of a workspace with several checkouts. Only the row of
    /// a task has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    checkout: Option<Option<String>>,
    /// The variable that receives it.
    variable: String,
    /// The store that holds it, such as `1password`.
    store: String,
    /// The reference that the store reads, such as `op://vault/item/field`.
    reference: String,
    /// The file that names the reference, in the first workspace that waits.
    file: String,
    /// Whether the unit does not start, or the task does not run, without it.
    required: bool,
    /// Whether any unit that the approval covers is known to run outside the
    /// sandbox, such as one of another workspace. Every task does.
    outside_sandbox: bool,
}

impl SecretRow {
    /// Returns the row of `asked`, whose unit or task runs `outside_sandbox`.
    fn of(asked: &AskedSecret, outside_sandbox: bool) -> Self {
        Self {
            unit: asked.consumer.unit().map(str::to_owned),
            task: asked.consumer.task().map(|task| task.name().to_string()),
            checkout: asked
                .consumer
                .task()
                .map(|task| task.checkout().map(str::to_owned)),
            variable: asked.variable.clone(),
            store: asked.store.clone(),
            reference: asked.reference.clone(),
            file: shown(&asked.file),
            required: asked.required,
            outside_sandbox,
        }
    }
}

impl GrantList {
    /// Returns what `waiting` lists, and whether the run `granted` it.
    pub(super) fn new(waiting: Waiting, granted: bool, selected: &Selected) -> Self {
        let lines = Entries::of(&waiting.repositories).lines;
        Self {
            granted,
            repositories: waiting
                .repositories
                .into_iter()
                .zip(lines)
                .map(|(waits, lines)| RepositoryRow {
                    repository: waits.repository().to_owned(),
                    paths: waits.paths().iter().map(|path| shown(path)).collect(),
                    asks: waits.growth().map(Growth::sentences).unwrap_or_default(),
                    secrets: {
                        let row = |asked| SecretRow::of(asked, waits.reads_outside(asked));
                        waits.secrets().map(row).collect()
                    },
                    workspaces: waits.workspaces,
                    lines,
                })
                .collect(),
            skipped: waiting.skipped,
            command: selected.command(),
        }
    }

    /// Returns how many whole workspaces were left out, and the number of them
    /// and of single tasks in words, such as `1 workspace and 2 tasks`.
    fn left_out(&self) -> (usize, String) {
        let tasks = self.skipped.iter().filter(|skipped| skipped.task.is_some());
        let tasks = tasks.count();
        let whole = self.skipped.len().saturating_sub(tasks);
        let words = [(whole, "workspace", "workspaces"), (tasks, "task", "tasks")]
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, one, many)| counted(count, one, many));
        (whole, words.collect::<Vec<_>>().join(" and "))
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
            writeln!(formatter, "{}", skipped.line())?;
        }
        let count = self.repositories.len();
        match (self.granted, count) {
            (_, 0) if self.skipped.is_empty() => write!(
                formatter,
                "No repository waits for a person's grant of permissions or secrets."
            ),
            // What mxv could not check may wait.
            (_, 0) => write!(
                formatter,
                "No repository waits among the {} that mxv could check. It left out {}, which the lines above name.",
                if self.left_out().0 == 0 {
                    "tasks and units"
                } else {
                    "workspaces"
                },
                self.left_out().1
            ),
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
