//! The result of `mxv grant`: the repositories that wait, or that it
//! granted, as a document and as text.

use std::collections::BTreeSet;
use std::fmt;

use multiverse::{AskedSecret, GrantRepository};
use schemars::JsonSchema;
use serde::Serialize;

use super::entries::Entries;
use super::waiting::{Known, Skipped, Waiting};
use super::waits::Waits;
use super::{Selected, counts, details, named_apart, workspaces_noun};
use crate::archive::counted;
use crate::failures::shown;

/// What `mxv grant` printed: the repositories that wait, or that it
/// granted, the routine access that needs no yes, and the workspaces it left out.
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
    /// Each repository whose units have routine access, which needs no person's
    /// yes, once, in name order. A repository can stand here and in
    /// `repositories`.
    pub(super) routine: Vec<RoutineRow>,
    /// The details of each repository of the two lists, for `--verbose`.
    #[serde(skip)]
    details: Vec<String>,
    /// How much of the routine access the text prints.
    #[serde(skip)]
    routine_as: RoutineAs,
    /// The command that grants the listed repositories.
    #[serde(skip)]
    command: String,
}

/// The routine access of the units of one repository.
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

/// The routine access of one unit.
#[derive(Debug, Serialize, JsonSchema)]
struct RoutineUnit {
    /// The unit.
    unit: String,
    /// Each permission in plain words, such as `connect to db`.
    permissions: Vec<String>,
}

impl RoutineRow {
    /// Returns the row of `known`.
    fn of(known: &Known) -> Self {
        let paths = known.repository.paths().iter();
        let units = known.routine.units();
        Self {
            repository: known.repository.repository().to_owned(),
            paths: paths.map(|path| shown(path)).collect(),
            workspaces: known.workspaces.clone(),
            units: units
                .map(|(unit, permissions)| RoutineUnit {
                    unit: unit.to_owned(),
                    permissions,
                })
                .collect(),
        }
    }
}

/// How much of the routine access the text of a [`GrantList`] prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RoutineAs {
    /// Nothing, for a run without `--list`, which has no `--verbose`.
    Nothing,
    /// The number of permissions.
    Count,
    /// Every detail of each repository, for `--verbose`.
    Details,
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
        let heads: Vec<String> = waiting
            .repositories
            .iter()
            .map(|waits| {
                let all = waiting.repositories.iter().map(Waits::grants);
                named_apart(waits.grants(), all)
            })
            .collect();
        Self {
            granted,
            details: every_detail(&waiting),
            routine_as: RoutineAs::Count,
            routine: waiting.routine.iter().map(RoutineRow::of).collect(),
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
                    asks: waits.sentences(),
                    secrets: {
                        let row = |asked| SecretRow::of(asked, waits.reads_outside(asked));
                        waits.secrets().map(row).collect()
                    },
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

    /// Returns this list, whose text prints the routine access as `routine_as`
    /// says.
    pub(super) const fn showing(mut self, routine_as: RoutineAs) -> Self {
        self.routine_as = routine_as;
        self
    }

    /// Returns the number of repositories and of workspaces of the list in words.
    fn counted(&self) -> String {
        counts(self.repositories.iter().map(|row| row.of_workspace))
    }

    /// Reports whether the text prints every detail.
    fn is_verbose(&self) -> bool {
        self.routine_as == RoutineAs::Details
    }

    /// Returns the number of routine permissions.
    fn routine_count(&self) -> usize {
        let units = self.routine.iter().flat_map(|row| &row.units);
        units.map(|unit| unit.permissions.len()).sum()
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

    /// Writes the repositories that wait and what for, or every detail of each
    /// repository.
    fn fmt_repositories(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_verbose() {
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

    /// Writes what follows a list for which nothing waits: every detail of each
    /// repository, or the number of the routine permissions.
    fn fmt_routine(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_verbose() && !self.details.is_empty() {
            return write!(formatter, "\n\n{}", self.details.join("\n\n"));
        }
        match self.routine_words() {
            Some(words) => write!(formatter, "\n{words}"),
            None => Ok(()),
        }
    }

    /// Returns the sentence with the number of routine permissions, or `None`
    /// when there are none or the text leaves them out.
    fn routine_words(&self) -> Option<String> {
        match self.routine_count() {
            _ if self.routine_as == RoutineAs::Nothing => None,
            0 => None,
            1 => Some("1 routine permission needs no yes; add --verbose to list it.".to_owned()),
            count => Some(format!(
                "{count} routine permissions need no yes; add --verbose to list them."
            )),
        }
    }
}

/// Returns the details of each repository of `waiting` that waits or has routine
/// access, in name order.
fn every_detail(waiting: &Waiting) -> Vec<String> {
    let waits = waiting.repositories.iter();
    let mut blocks: Vec<(&GrantRepository, String)> = waits
        .map(|waits| {
            let repository = waits.grants();
            let routine = waits.routine();
            let block = details::block(repository, &waits.workspaces, Some(waits), routine);
            (repository, block)
        })
        .collect();
    for known in &waiting.routine {
        let repository = &known.repository;
        if !blocks
            .iter()
            .any(|(listed, _)| listed.same_grant(repository))
        {
            let block = details::block(repository, &known.workspaces, None, &known.routine);
            blocks.push((repository, block));
        }
    }
    blocks.sort_by(|(left, _), (right, _)| left.order().cmp(&right.order()));
    blocks.into_iter().map(|(_, block)| block).collect()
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
                    "No repository waits for a person's grant of permissions or secrets."
                )?;
                self.fmt_routine(formatter)
            }
            // What mxv could not check may wait.
            (_, 0) => {
                write!(
                    formatter,
                    "No repository waits among the {} that mxv could check. It left out {}, which the lines above name.",
                    if self.left_out().0 == 0 {
                        "tasks and units"
                    } else {
                        "workspaces"
                    },
                    self.left_out().1
                )?;
                self.fmt_routine(formatter)
            }
            (true, 1) => write!(
                formatter,
                "Granted {}. `mxv up -w <name>` starts each of its workspaces without asking.",
                self.counted()
            ),
            (true, _) => write!(
                formatter,
                "Granted {}. `mxv up -w <name>` starts each workspace without asking.",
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
                if let (false, Some(words)) = (self.is_verbose(), self.routine_words()) {
                    write!(formatter, "\n{words}")?;
                }
                write!(
                    formatter,
                    "\nA person grants these at a terminal with: {}",
                    self.command
                )
            }
        }
    }
}
