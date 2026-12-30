//! Finds the task that a name means among the checkouts of a workspace.

use multiverse::Workspace;
use multiverse::{MiseListing, MiseTaskName, Task, TaskHome, TaskName, each_in_quotes, in_quotes};

use crate::failures::MxvFailure;
use crate::processes::Context;
use crate::run::{SharedTask, TaskFailure, TaskRow};
use crate::run_failures::{RunFailure, TaskCall};

/// The source that a row names for a declared task.
const DECLARED: &str = "mxv.toml";

/// The source that a row names for a mise task.
const MISE: &str = "mise";

/// A task that the lookup found. It is the only key that the lookup
/// returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TaskRef<'a> {
    /// A task under `[tasks.<name>]` of a manifest, with the task.
    Declared(TaskName, &'a Task),
    /// A task that mise listed.
    Mise(MiseTaskName),
}

/// One place that holds tasks, with what mise said about it.
#[derive(Debug)]
pub(super) struct Home {
    /// The manifest's tasks and where they run.
    pub(super) tasks: TaskHome,
    /// What mise listed. A workspace manifest of several checkouts has no
    /// directory of its own that mise reads, so it lists nothing.
    pub(super) mise: MiseListing,
}

impl Home {
    /// Returns the name of the task in this place that `name` refers to, a
    /// declared one first, and whether mise lists the name as well.
    fn find(&self, name: &str) -> Option<(TaskRef<'_>, bool)> {
        let mise = MiseTaskName::new(name).filter(|name| match &self.mise {
            MiseListing::Listed(names) => names.contains(name),
            MiseListing::Missing | MiseListing::Refused { .. } => false,
        });
        match TaskName::new(name)
            .ok()
            .and_then(|name| self.tasks.tasks.get_key_value(&name))
        {
            Some((declared, task)) => {
                Some((TaskRef::Declared(declared.clone(), task), mise.is_some()))
            }
            None => mise.map(|mise| (TaskRef::Mise(mise), false)),
        }
    }

    /// Returns the rows of this place: its declared tasks, then each mise
    /// task that no declared task hides.
    pub(super) fn rows(&self) -> Vec<TaskRow> {
        let checkout = &self.tasks.checkout;
        let declared = self.tasks.tasks.iter().map(|(name, task)| TaskRow {
            name: name.to_string(),
            source: DECLARED.to_owned(),
            checkout: checkout.clone(),
            gate: task.gate,
        });
        let listed: &[MiseTaskName] = match &self.mise {
            MiseListing::Listed(names) => names,
            MiseListing::Missing | MiseListing::Refused { .. } => &[],
        };
        let mise = listed
            .iter()
            .filter(|name| {
                TaskName::new(name.as_str())
                    .ok()
                    .is_none_or(|name| !self.tasks.tasks.contains_key(&name))
            })
            .map(|name| TaskRow {
                name: name.to_string(),
                source: MISE.to_owned(),
                checkout: checkout.clone(),
                gate: true,
            });
        declared.chain(mise).collect()
    }
}

/// Returns the sentence that says mise refused to list the tasks of `home`,
/// or `None`.
fn refusal(home: &Home) -> Option<String> {
    let MiseListing::Refused { message } = &home.mise else {
        return None;
    };
    let place = home
        .tasks
        .checkout
        .as_deref()
        .map_or_else(|| "the workspace manifest".to_owned(), in_quotes);
    Some(format!(
        "mise did not list the tasks of {place}, so mxv offers none of them: {message}"
    ))
}

/// Returns every place that holds the workspace's tasks, or the checkout
/// that `repo` names when it names one, asks mise about each checkout among
/// them, and prints mise's refusals on standard error.
pub(super) fn homes(
    context: &Context,
    repo: Option<&String>,
) -> Result<Vec<Home>, crumbkit::Error> {
    let tasks = context
        .workspace
        .task_homes()
        .map_err(RunFailure::manifest_of(&context.workspace))?;
    let homes: Vec<Home> = narrowed(&context.workspace, tasks, repo)?
        .into_iter()
        .map(|tasks| {
            let mise = if tasks.checkout.is_some() {
                context.runs.mise_tasks(&tasks.root)
            } else {
                MiseListing::Listed(Vec::new())
            };
            Home { tasks, mise }
        })
        .collect();
    let refusals: Vec<String> = homes.iter().filter_map(refusal).collect();
    crate::warn(&refusals);
    Ok(homes)
}

/// Keeps the home of the checkout that `--repo` names, when it names one.
pub(crate) fn narrowed(
    workspace: &Workspace,
    homes: Vec<TaskHome>,
    repo: Option<&String>,
) -> Result<Vec<TaskHome>, MxvFailure> {
    let Some(repo) = repo else {
        return Ok(homes);
    };
    let kept: Vec<TaskHome> = homes
        .into_iter()
        .filter(|home| home.checkout.as_ref() == Some(repo))
        .collect();
    if kept.is_empty() {
        return Err(MxvFailure::CheckoutNotFound {
            name: workspace.name.to_string(),
            checkout: repo.clone(),
            checkouts: workspace
                .checkouts
                .iter()
                .map(|checkout| checkout.name.clone())
                .collect(),
        });
    }
    Ok(kept)
}

/// A task that the lookup found, and the place that holds it.
#[derive(Debug)]
pub(super) struct Found<'a> {
    /// The task.
    pub(super) reference: TaskRef<'a>,
    /// The place.
    pub(super) home: &'a Home,
    /// A sentence that says the lookup chose it over another.
    pub(super) note: Option<String>,
}

/// Returns the task of `homes` that `name` refers to. A refusal's steps keep
/// the flags and the words of `call`, the run that the caller asked for.
///
/// In one place a declared task wins a clash with a mise task, with a note.
/// The workspace manifest of a workspace with several checkouts holds tasks
/// for the whole workspace, so one of its tasks wins over a checkout's,
/// with a note. A name that several checkouts hold is refused.
pub(super) fn resolve<'a>(
    workspace: &str,
    homes: &'a [Home],
    name: &str,
    call: &TaskCall,
) -> Result<Found<'a>, TaskFailure> {
    let hits: Vec<(&Home, TaskRef<'a>, bool)> = homes
        .iter()
        .filter_map(|home| home.find(name).map(|(found, both)| (home, found, both)))
        .collect();
    let shared = hits.iter().find(|(home, ..)| home.tasks.checkout.is_none());
    let chosen = match (shared, hits.as_slice()) {
        (Some(shared), _) => shared,
        (None, [only]) => only,
        (None, []) => {
            return Err(TaskFailure::Unknown {
                workspace: workspace.to_owned(),
                task: name.to_owned(),
                names: names(homes),
                mise_unasked: homes
                    .iter()
                    .any(|home| matches!(home.mise, MiseListing::Missing)),
            });
        }
        (None, several) => {
            return Err(TaskFailure::Ambiguous(SharedTask {
                workspace: workspace.to_owned(),
                task: name.to_owned(),
                call: Box::new(call.clone()),
                checkouts: several
                    .iter()
                    .filter_map(|(home, ..)| home.tasks.checkout.clone())
                    .collect(),
            }));
        }
    };
    let (home, reference, both) = chosen;
    let hidden: Vec<&str> = hits
        .iter()
        .filter_map(|(home, ..)| home.tasks.checkout.as_deref())
        .collect();
    let note = if shared.is_some() && !hidden.is_empty() {
        Some(format!(
            "{} is in the workspace manifest and in {}, so mxv runs the one in the workspace manifest; --repo runs a checkout's",
            in_quotes(name),
            each_in_quotes(&hidden, ", ")
        ))
    } else {
        both.then(|| {
            format!(
                "{} is declared in {DECLARED} and listed by mise, so mxv runs the one in {DECLARED}", in_quotes(name)
            )
        })
    };
    Ok(Found {
        reference: reference.clone(),
        home,
        note,
    })
}

/// Returns every task name of `homes`, once each, in name order.
pub(super) fn names(homes: &[Home]) -> Vec<String> {
    let mut names: Vec<String> = homes
        .iter()
        .flat_map(Home::rows)
        .map(|row| row.name)
        .collect();
    names.sort();
    names.dedup();
    names
}
