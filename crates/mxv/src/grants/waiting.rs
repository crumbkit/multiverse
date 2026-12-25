//! Finds the repositories that the selected workspaces wait on, each once,
//! and the workspaces left out with why.

use multiverse::{
    GrantRepository, Granting, Outside, Runs, SecretAsk, Store, TaskSecrets, Workspace,
    WorkspaceState,
};
use schemars::JsonSchema;
use serde::Serialize;

use super::Selected;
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
    /// Each workspace left out, with why.
    pub(super) skipped: Vec<Skipped>,
}

/// A workspace that `mxv grant` left out, and why.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct Skipped {
    /// The workspace's name.
    pub(super) workspace: String,
    /// Why it was left out, such as the error of its manifest.
    pub(super) reason: String,
}

impl Waiting {
    /// Adds `waits` to that of the same repositories, or lists it when they
    /// are new.
    fn add(&mut self, waits: Waits) {
        let mut waits = Some(waits);
        for listed in &mut self.repositories {
            waits = waits.and_then(|waits| listed.merge(waits));
        }
        self.repositories.extend(waits);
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
            let unread = records.problems.into_iter().map(|problem| Skipped {
                workspace: record_name(&problem),
                reason: MxvFailure::from(problem).to_string(),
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
    };
    let mut known = Vec::new();
    for workspace in workspaces {
        match waits_of(runs, store, &workspace, save_ids, &mut known)? {
            Ok(None) => {}
            Ok(Some(waits)) => waiting.add(waits),
            Err(reason) => waiting.skipped.push(Skipped {
                workspace: workspace.name.to_string(),
                reason,
            }),
        }
    }
    for waits in &mut waiting.repositories {
        for (repository, outside) in &known {
            waits.know(repository, outside);
        }
    }
    waiting.repositories.sort_by(|left, right| {
        (left.repository(), left.paths()).cmp(&(right.repository(), right.paths()))
    });
    Ok(waiting)
}

/// Returns the permissions and the secrets that the units and the tasks of
/// `workspace` ask for beyond its repository's grants, `None` when the grants cover them or it
/// has no manifest, or the reason it is left out, such as a secret grant file
/// that cannot be read. It adds to `known` which units run outside the sandbox
/// as soon as it has read the manifest. It reads no secret.
fn waits_of(
    runs: &Runs,
    store: &Store,
    workspace: &Workspace,
    save_ids: bool,
    known: &mut Vec<(GrantRepository, Outside)>,
) -> Result<Result<Option<Waits>, String>, MxvFailure> {
    if let Err(unfinished) = refuse_unfinished(workspace, runs.mirrors()) {
        return Ok(Err(unfinished.to_string()));
    }
    let manifest = match workspace.manifest() {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(Ok(None)),
        Err(error) => return Ok(Err(error.to_string())),
    };
    if let Some(repository) = GrantRepository::of(workspace) {
        let outside = runs.outside(&repository, workspace, &manifest);
        known.push((repository, outside));
    }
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
    let permissions = match runs.granting(&id, workspace, &manifest, &[]) {
        Ok(Granting::Covered) => None,
        Ok(Granting::Asks(ask)) => Some(ask),
        Ok(Granting::Unrunnable(unrunnable)) => return Ok(Err(unrunnable.message)),
        Ok(Granting::UnknownProcess(unit)) => {
            return Ok(Err(format!("the manifest declares no unit named {unit}")));
        }
        Err(error) => return Ok(Err(MxvFailure::from(error).to_string())),
    };
    let secrets = match runs.secret_granting(&id, workspace, &manifest, &[]) {
        Ok(Ok(secrets)) => secrets,
        Ok(Err(unrunnable)) => return Ok(Err(unrunnable.message)),
        Err(error) => return Ok(Err(MxvFailure::from(error).to_string())),
    };
    let tasks = workspace.task_homes().map_err(|error| error.to_string());
    let tasks = tasks.and_then(|homes| {
        TaskSecrets::declared(workspace, &homes).map_err(|unrunnable| unrunnable.message)
    });
    let tasks = match tasks {
        Ok(tasks) => tasks,
        Err(reason) => return Ok(Err(reason)),
    };
    let of_tasks: Vec<SecretAsk> =
        match runs.task_secret_granting(&id, workspace, &manifest, &tasks) {
            Ok(Ok(asks)) => asks,
            Ok(Err(unrunnable)) => return Ok(Err(unrunnable.message)),
            Err(error) => return Ok(Err(MxvFailure::from(error).to_string())),
        };
    let outside = runs.outside(
        &GrantRepository::with_id(workspace, &id),
        workspace,
        &manifest,
    );
    let waits = Waits::new(
        workspace,
        &id,
        outside,
        permissions,
        secrets.into_iter().chain(of_tasks),
    );
    Ok(Ok(waits))
}
