//! Finds the repositories that the selected workspaces wait on, each once,
//! and the workspaces left out with why.

use multiverse::{
    GrantRepository, Granting, Outside, Routine, Runs, Store, TaskSecrets, Workspace,
    WorkspaceState,
};

use super::Selected;
use super::skipped::Skipped;
use super::waits::Waits;
use crate::clean::record_name;
use crate::failures::MxvFailure;
use crate::processes::refuse_unfinished;

/// The repositories that the selected workspaces wait on, and the
/// workspaces left out.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    /// Each repository once, in name order, with what its units ask for.
    pub(super) repositories: Vec<Waits>,
    /// Each workspace left out, and each task and each repository's secrets left
    /// out alone, with why.
    pub(super) skipped: Vec<Skipped>,
    /// Each repository with routine access once, in name order, whether or not
    /// it waits.
    pub(super) routine: Vec<Known>,
}

/// The routine access of one repository.
#[derive(Debug)]
pub(crate) struct Known {
    /// The repository.
    pub(super) repository: GrantRepository,
    /// The workspaces whose units have it, in name order.
    pub(super) workspaces: Vec<String>,
    /// The access, without what the repository waits for.
    pub(super) routine: Routine,
}

/// What one workspace waits for and its routine access, each by repository.
type Found = (Vec<Waits>, Vec<Known>);

impl Waiting {
    /// Adds `known`, the routine access of one workspace, to that of the same
    /// repository.
    fn learn(&mut self, known: Known) {
        if known.routine.count() == 0 {
            return;
        }
        let mut listed = self.routine.iter_mut();
        if let Some(listed) = listed.find(|listed| listed.repository.same_grant(&known.repository))
        {
            listed.workspaces.extend(known.workspaces);
            listed.routine.merge(known.routine);
        } else {
            self.routine.push(known);
        }
    }

    /// Gives each repository that waits its routine access, and leaves out of the
    /// routine access what the repository waits for.
    fn settle(&mut self) {
        for waits in std::mem::take(&mut self.repositories) {
            let mut listed = self.routine.iter_mut();
            let known = listed.find(|known| known.repository.same_grant(waits.grants()));
            let waits = match known {
                Some(known) => {
                    let waits = waits.with_routine(std::mem::take(&mut known.routine));
                    known.routine = waits.routine().clone();
                    waits
                }
                None => waits,
            };
            self.repositories.push(waits);
        }
        self.routine.retain(|known| known.routine.count() > 0);
        self.repositories
            .sort_by(|left, right| left.grants().order().cmp(&right.grants().order()));
        let order = |left: &Known, right: &Known| {
            let left = left.repository.order();
            left.cmp(&right.repository.order())
        };
        self.routine.sort_by(order);
    }

    /// Returns the names of the repositories, in order.
    pub(super) fn names(&self) -> Vec<String> {
        self.repositories
            .iter()
            .map(|waits| waits.repository().to_owned())
            .collect()
    }

    /// Returns one sentence for each unit of each repository.
    #[cfg(test)]
    pub(super) fn sentences(&self) -> Vec<String> {
        self.repositories
            .iter()
            .filter_map(Waits::growth)
            .flat_map(multiverse::phase::Growth::sentences)
            .collect()
    }

    /// Returns the names of the workspaces left out.
    #[cfg(test)]
    pub(super) fn skipped_names(&self) -> Vec<&str> {
        self.skipped
            .iter()
            .map(|skipped| skipped.workspace.as_str())
            .collect()
    }
}

/// Returns the workspaces that `selected` names, each read from `store`:
/// every live workspace, or each named one, and for every live workspace each
/// record that cannot be read, which may be one's, with why.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when a named workspace has no record,
/// and the failure of a record that cannot be read.
fn selected_workspaces(
    store: &Store,
    selected: &Selected,
) -> Result<(Vec<Workspace>, Vec<Skipped>), MxvFailure> {
    let workspaces: Result<Vec<Workspace>, MxvFailure> = match selected {
        Selected::All => {
            let records = store.list()?;
            let live = records
                .workspaces
                .into_iter()
                .filter(|workspace| workspace.state() == WorkspaceState::Live);
            let unread = records.problems.into_iter().map(|problem| {
                let name = record_name(&problem);
                Skipped::whole(name, MxvFailure::from(problem).to_string())
            });
            return Ok((live.collect(), unread.collect()));
        }
        Selected::Named(names) => names
            .iter()
            .map(|name| {
                store.read(name)?.ok_or_else(|| MxvFailure::NotFound {
                    name: name.to_string(),
                })
            })
            .collect(),
    };
    Ok((workspaces?, Vec::new()))
}

/// Returns the repositories that the workspaces of `selected` wait on, each
/// once, in name order, and the workspaces left out with why. When
/// `save_ids` holds, a workspace whose record holds no stable id gets one,
/// saved under the workspace's lock, which it releases before it returns;
/// otherwise such a workspace is left out and nothing is written. It writes
/// no grant.
///
/// # Errors
///
/// Returns the failures of [`selected_workspaces`], and those of taking a
/// workspace's lock and saving its id.
pub(crate) fn waiting(
    runs: &Runs,
    store: &Store,
    selected: &Selected,
    save_ids: bool,
) -> Result<Waiting, MxvFailure> {
    let (mut workspaces, skipped) = selected_workspaces(store, selected)?;
    // The first workspace of each repository names the files of its secrets.
    workspaces.sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));
    let mut waiting = Waiting {
        repositories: Vec::new(),
        skipped,
        routine: Vec::new(),
    };
    let mut known = Vec::new();
    for workspace in workspaces {
        let mut tasks = Vec::new();
        match waits_of(runs, store, &workspace, save_ids, &mut known, &mut tasks)? {
            Ok(found) => {
                waiting.skipped.extend(tasks);
                let (waits, routine) = found;
                for known in routine {
                    waiting.learn(known);
                }
                for waits in waits {
                    waits.add_to(&mut waiting.repositories);
                }
            }
            Err(reason) => {
                let name = workspace.name.to_string();
                waiting.skipped.push(Skipped::whole(name, reason));
            }
        }
    }
    for waits in &mut waiting.repositories {
        for (repository, outside) in &known {
            waits.know(repository, outside);
        }
    }
    waiting.settle();
    Ok(waiting)
}

/// Returns the permissions and the secrets that the units and the tasks of
/// `workspace` ask for beyond the grants, by repository, with the routine access
/// of its units, which are none for a workspace without a manifest, or the reason
/// it is left out, such as a permission grant file that cannot be read. It adds to
/// `known` which units run outside the sandbox as soon as it has read the
/// manifest, and to `left` each task whose secrets cannot be planned and each
/// repository whose secret grant file cannot be read, which keep nothing else from
/// its approval. It reads no secret.
fn waits_of(
    runs: &Runs,
    store: &Store,
    workspace: &Workspace,
    save_ids: bool,
    known: &mut Vec<(GrantRepository, Outside)>,
    left: &mut Vec<Skipped>,
) -> Result<Result<Found, String>, MxvFailure> {
    if let Err(unfinished) = refuse_unfinished(workspace, runs.mirrors()) {
        return Ok(Err(unfinished.to_string()));
    }
    let manifest = match workspace.manifest() {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(Ok(Found::default())),
        Err(error) => return Ok(Err(error.to_string())),
    };
    known.extend(runs.outside(workspace, workspace.id.as_ref(), &manifest));
    let id = match &workspace.id {
        Some(id) => id.clone(),
        None if save_ids => {
            let lock = runs.lock(&workspace.name)?;
            runs.stable_id(&lock, store, &workspace.name)?
        }
        None => {
            return Ok(Err(
                "its record holds no stable id yet, which `mxv grant` at a terminal or `mxv up` saves"
                    .to_owned(),
            ));
        }
    };
    let access = match runs.access(&id, workspace, &manifest, &[]) {
        Ok(access) => access,
        Err(error) => return Ok(Err(MxvFailure::from(error).to_string())),
    };
    let permissions = match access.granting {
        Granting::Covered => Vec::new(),
        Granting::Asks(asks) => asks,
        Granting::Unrunnable(unrunnable) => return Ok(Err(unrunnable.message)),
        Granting::UnknownProcess(unit) => {
            return Ok(Err(format!("the manifest declares no unit named {unit}")));
        }
    };
    let mut secrets = match runs.secret_granting(&id, workspace, &manifest, &[]) {
        Ok(secrets) => secrets,
        Err(unrunnable) => return Ok(Err(unrunnable.message)),
    };
    let tasks = workspace.task_homes().map_err(|error| error.to_string());
    let tasks = tasks.and_then(|homes| {
        TaskSecrets::declared(workspace, &homes).map_err(|unrunnable| unrunnable.message)
    });
    let tasks = match tasks {
        Ok(tasks) => tasks,
        Err(reason) => return Ok(Err(reason)),
    };
    let (of_tasks, refused) = runs.task_secret_granting(&id, workspace, &manifest, &tasks);
    secrets.add(of_tasks);
    left.extend(secrets.unread.into_iter().map(|(repository, error)| {
        let reason = MxvFailure::from(error).to_string();
        Skipped::of_secrets(workspace.name.to_string(), &repository, reason)
    }));
    left.extend(refused.into_iter().map(|(task, unrunnable)| {
        Skipped::of_task(workspace.name.to_string(), &task, unrunnable.message)
    }));
    let outside = runs.outside(workspace, Some(&id), &manifest);
    let waits = Waits::of(workspace, permissions, secrets.asks, &outside);
    let routine = access
        .routine
        .into_iter()
        .map(|(repository, routine)| Known {
            repository,
            workspaces: vec![workspace.name.to_string()],
            routine,
        });
    Ok(Ok((waits, routine.collect())))
}
