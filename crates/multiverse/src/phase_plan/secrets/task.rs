//! The secrets that a declared task lists in `secrets`.
//!
//! mxv finds them in the starmap file of the task, which its `starmap` key
//! names, or else `<dir>/starmap.toml`, and keeps only the variables that the
//! task lists. Each has a reference, in the file's bind or in the source of a
//! `[secrets.<NAME>]` table, because a person approves a task's secrets by
//! reference. A secret that the Keychain keeps and a generated value belong to
//! one unit, so a task receives neither. A deployed table's `secret` entry
//! names a unit, so it changes nothing for a task.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phase::GrantPlace;
use starmap::Source;

use super::declared::Declared;
use super::reparsed::keeping;
use super::{Consumer, TaskConsumer, UnitSecrets, sources};
use crate::lookup::TaskHome;
use crate::manifest::{Process, Task, TaskName};
use crate::name::quoted;
use crate::phase_plan::{Inputs, Unrunnable, UnrunnableKind, placed, provided};
use crate::record::Workspace;

/// A declared task that lists secrets, and the place that declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSecrets {
    /// The task, as a question and its grant entries name it.
    consumer: TaskConsumer,
    /// The checkout or the workspace manifest that declares it.
    pub(crate) place: Option<GrantPlace>,
    /// The directory that the paths of `task` are relative to.
    root: PathBuf,
    /// The task.
    task: Task,
}

impl TaskSecrets {
    /// Returns the task `name` of `home`, one of the task homes of
    /// `workspace`, or `None` when it lists no secret.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when phase refuses the name of its entries, which
    /// never happens for a task's name.
    pub fn of(
        workspace: &Workspace,
        home: &TaskHome,
        name: &TaskName,
        task: &Task,
    ) -> Result<Option<Self>, Unrunnable> {
        if task.secrets.is_empty() {
            return Ok(None);
        }
        let folder = home.checkout.as_ref();
        let checkout =
            folder.and_then(|folder| workspace.checkouts.iter().find(|one| one.name == *folder));
        let shared = checkout.is_some_and(|checkout| {
            let mut others = workspace.checkouts.iter();
            others.any(|one| one.name != checkout.name && one.source == checkout.source)
        });
        Ok(Some(Self {
            consumer: TaskConsumer::new(
                name.clone(),
                folder.cloned(),
                workspace.has_several_checkouts(),
                shared,
            )?,
            place: match folder {
                Some(_) => checkout.map(|checkout| GrantPlace::Checkout(checkout.source.clone())),
                None => Some(GrantPlace::Workspace),
            },
            root: home.root.clone(),
            task: task.clone(),
        }))
    }

    /// Returns each task of `homes`, the task homes of `workspace`, that lists
    /// a secret.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TaskSecrets::of`].
    pub fn declared(workspace: &Workspace, homes: &[TaskHome]) -> Result<Vec<Self>, Unrunnable> {
        let tasks = homes.iter().flat_map(|home| {
            home.tasks
                .iter()
                .map(move |(name, task)| (home, name, task))
        });
        tasks
            .filter_map(|(home, name, task)| Self::of(workspace, home, name, task).transpose())
            .collect()
    }

    /// Returns the task, whose text names it, such as `the task report`.
    #[must_use]
    pub const fn consumer(&self) -> &TaskConsumer {
        &self.consumer
    }

    /// Returns the variables that the task lists.
    pub(crate) fn names(&self) -> &[String] {
        &self.task.secrets
    }

    /// Returns a process that runs where the task runs and has its starmap
    /// file, so that the file is found and checked as a process's is.
    fn as_process(&self) -> Process {
        Process {
            argv: self.task.argv.clone(),
            cwd: self.root.join(&self.task.dir),
            env: BTreeMap::new(),
            ports: BTreeMap::new(),
            listen: None,
            ready: None,
            depends_on: Vec::new(),
            other_units: Vec::new(),
            oneshot: false,
            permissions: None,
            needs: Vec::new(),
            build: None,
            gate: true,
            hosts: Vec::new(),
            starmap: self.task.starmap.as_ref().map(|file| self.root.join(file)),
        }
    }
}

/// Returns the secrets that `task` lists, from one read of its starmap file.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the file cannot be read or does not parse, and
/// of [`UnrunnableKind::TaskSecret`] for the first name that gives no secret
/// with a reference.
pub(crate) fn of_task(inputs: &Inputs<'_>, task: &TaskSecrets) -> Result<UnitSecrets, Unrunnable> {
    let name = task.consumer.name().as_str();
    let task_q = quoted(name);
    let process = task.as_process();
    // A task is no unit, so its failure names none.
    let of_the_task = |failure: Unrunnable| Unrunnable {
        unit: None,
        message: format!("the secrets of the task {task_q}: {}", failure.message),
        kind: failure.kind,
    };
    let (source, _) = placed(inputs, name, &process).map_err(of_the_task)?;
    let found = provided::spec_of(inputs, name, &process).map_err(of_the_task)?;
    let file = provided::starmap_file(inputs.checkout, &process).0;
    let (relative, shown) = provided::file_shown(&file, &source);
    let refused = |variable: &str, why: &str| Unrunnable {
        kind: UnrunnableKind::TaskSecret {
            variable: variable.to_owned(),
            file: relative.clone(),
        },
        unit: None,
        message: format!(
            "the task {task_q} lists {} in `secrets`, and the starmap file {shown} {why}",
            quoted(variable)
        ),
    };
    let Some((spec, file)) = found else {
        let first = task.names().first().map_or("", String::as_str);
        return Err(refused(first, "does not exist"));
    };
    let tables = sources::tables(inputs, &source);
    let mut declared = Vec::new();
    for variable in task.names() {
        let found = spec
            .variables()
            .find(|(name, _)| name.as_str() == variable.as_str());
        let Some((name, found)) = found else {
            return Err(refused(variable, "does not declare it"));
        };
        if !matches!(found.source(), Source::Secret { .. }) {
            return Err(refused(
                variable,
                "does not declare it with source = \"secret\"",
            ));
        }
        let secret = Declared::of(name, found, &tables, &[], &file);
        let Some(secret) = secret.filter(|secret| secret.source.reference().is_some()) else {
            return Err(refused(variable, "declares it without a reference"));
        };
        declared.push(secret);
    }
    let read_by_starmap: Vec<&str> = declared
        .iter()
        .filter(|declared| !matches!(declared.source, super::SecretSource::Host(_)))
        .map(|declared| declared.name.as_str())
        .collect();
    let spec = keeping(spec, |variable| read_by_starmap.contains(&variable)).map_err(|reason| {
        Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: None,
            message: format!(
                "mxv cannot read the secrets of the task {task_q} from the starmap file {shown}: {reason}"
            ),
        }
    })?;
    Ok(UnitSecrets {
        consumer: Consumer::Task(Box::new(task.consumer.clone())),
        spec,
        source,
        declared,
        notes: Vec::new(),
    })
}
