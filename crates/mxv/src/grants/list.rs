//! The result of `mxv grant`: the repositories that wait, or that it
//! granted, as a document and as text.

use std::collections::BTreeSet;
use std::fmt;

use multiverse::AskedSecret;
use schemars::JsonSchema;
use serde::Serialize;

use super::entries::Entries;
use super::skipped::{Skipped, left_out};
use super::waiting::Waiting;
use super::waits::Waits;
use super::{Selected, counts, details, named_apart, workspaces_noun};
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
    /// be read, and each task and each repository's secrets left out alone.
    skipped: Vec<Skipped>,
    /// Always empty; retained for `mxv/grant-list/v1` schema compatibility.
    pub(super) routine: Vec<RoutineRow>,
    /// The details of each repository, for `--verbose`.
    #[serde(skip)]
    details: Vec<String>,
    /// Whether the text prints every detail, for `--verbose`.
    #[serde(skip)]
    verbose: bool,
    /// The command that grants the listed repositories.
    #[serde(skip)]
    command: String,
}

/// Retained for `mxv/grant-list/v1` schema compatibility; `routine` is always
/// empty.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RoutineRow {
    /// The repository's name, such as its folder.
    repository: String,
    /// The repository's source directories.
    paths: Vec<String>,
    /// The workspaces whose units have the access.
    workspaces: Vec<String>,
    /// Each unit with its routine access.
    units: Vec<RoutineUnit>,
}

/// Retained for `mxv/grant-list/v1` schema compatibility.
#[derive(Debug, Serialize, JsonSchema)]
struct RoutineUnit {
    /// The unit.
    unit: String,
    /// Each permission in plain words.
    permissions: Vec<String>,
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
    /// Always empty; retained for `mxv/grant-list/v1` schema compatibility.
    asks: Vec<String>,
    /// Each secret that a unit or a task reads and no person approved.
    secrets: Vec<SecretRow>,
    /// How the text names the repository: its name, with its paths when another
    /// repository of the list has the same name.
    #[serde(skip)]
    head: String,
    /// Whether the row is of a workspace's own units, which belong to no
    /// repository.
    #[serde(skip)]
    of_workspace: bool,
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
    /// Always true; mxv no longer sandboxes host processes, and this field is
    /// retained for `mxv/grant-list/v1` schema compatibility.
    outside_sandbox: bool,
}

impl SecretRow {
    /// Returns the row of `asked`.
    fn of(asked: &AskedSecret) -> Self {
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
            outside_sandbox: true,
        }
    }
}

impl GrantList {
    /// Returns what `waiting` lists, and whether the run `granted` it.
    pub(super) fn new(waiting: Waiting, granted: bool, selected: &Selected) -> Self {
        let lines = Entries::of(&waiting.repositories).lines;
        let heads: Vec<String> = waiting
            .repositories
            .iter()
            .map(|waits| {
                let all = waiting.repositories.iter().map(Waits::grants);
                named_apart(waits.grants(), all)
            })
            .collect();
        let detail_blocks: Vec<String> = waiting
            .repositories
            .iter()
            .map(|waits| details::block(waits.grants(), &waits.workspaces, waits))
            .collect();
        Self {
            granted,
            details: detail_blocks,
            verbose: false,
            routine: Vec::new(),
            repositories: waiting
                .repositories
                .into_iter()
                .zip(heads.into_iter().zip(lines))
                .map(|(waits, (head, lines))| RepositoryRow {
                    repository: waits.repository().to_owned(),
                    paths: waits
                        .grants()
                        .paths()
                        .iter()
                        .map(|path| shown(path))
                        .collect(),
                    asks: Vec::new(),
                    secrets: waits.secrets().map(SecretRow::of).collect(),
                    of_workspace: waits.is_workspace(),
                    workspaces: waits.workspaces,
                    head,
                    lines,
                })
                .collect(),
            skipped: waiting.skipped,
            command: selected.command(),
        }
    }

    /// Returns this list, whose text prints every detail when `verbose`.
    pub(super) const fn verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }

    /// Returns the number of repositories and of workspaces of the list in words.
    fn counted(&self) -> String {
        counts(self.repositories.iter().map(|row| row.of_workspace))
    }

    /// Writes the repositories that wait and what for, or every detail of each
    /// repository.
    fn fmt_repositories(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.verbose {
            return writeln!(formatter, "{}", self.details.join("\n\n"));
        }
        for row in &self.repositories {
            if row.of_workspace {
                writeln!(formatter, "  {}", row.head)?;
            } else {
                writeln!(
                    formatter,
                    "  {}, {} {}",
                    row.head,
                    workspaces_noun(row.workspaces.len()),
                    row.workspaces.join(", ")
                )?;
            }
            for line in &row.lines {
                writeln!(formatter, "    {line}")?;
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
            (_, 0) if self.skipped.is_empty() => {
                write!(
                    formatter,
                    "No repository waits for a person's grant of secrets."
                )
            }
            // What mxv could not check may wait.
            (_, 0) => write!(
                formatter,
                "No repository waits among the {} that mxv could check. It left out {}, which the lines above name.",
                if left_out(&self.skipped).0 == 0 {
                    "tasks and units"
                } else {
                    "workspaces"
                },
                left_out(&self.skipped).1
            ),
            (true, _) => write!(
                formatter,
                "Granted {}. mxv does not ask about these secrets again.",
                self.counted()
            ),
            (false, count) => {
                // One workspace can wait on several repositories.
                let workspaces = self.repositories.iter().flat_map(|row| &row.workspaces);
                let workspaces = workspaces.collect::<BTreeSet<_>>().len();
                let waiting = self.counted();
                let verb = if count == 1 { "waits" } else { "wait" };
                let spaces = workspaces_noun(workspaces);
                writeln!(
                    formatter,
                    "{waiting} {verb} for a person's grant ({workspaces} {spaces}):\n"
                )?;
                self.fmt_repositories(formatter)?;
                write!(
                    formatter,
                    "\nA person grants these at a terminal with: {}",
                    self.command
                )
            }
        }
    }
}
