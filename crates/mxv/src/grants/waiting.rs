//! Finds the repositories that the selected workspaces wait on, each once,
//! and the workspaces left out with why.

use multiverse::{Granting, PermissionAsk, Runs, Store, Workspace, WorkspaceState};
use schemars::JsonSchema;
use serde::Serialize;

use super::Selected;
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

/// One repository that waits, with the workspaces that wait on it.
#[derive(Debug)]
pub(super) struct Waits {
    /// What the units of every listed workspace of the repository ask for.
    pub(super) ask: PermissionAsk,
    /// The workspaces, in name order.
    pub(super) workspaces: Vec<String>,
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
    /// Adds the ask of `workspace` to the repository it names, or lists
    /// the repository when it is new.
    fn add(&mut self, ask: PermissionAsk, workspace: String) {
        for waits in &mut self.repositories {
            if waits.ask.merge(&ask) {
                waits.workspaces.push(workspace);
                return;
            }
        }
        self.repositories.push(Waits {
            ask,
            workspaces: vec![workspace],
        });
    }

    /// Returns the names of the repositories, in order.
    pub(super) fn names(&self) -> Vec<String> {
        self.repositories
            .iter()
            .map(|waits| waits.ask.repository().to_owned())
            .collect()
    }

    /// Returns one sentence for each unit of each repository.
    #[cfg(test)]
    pub(super) fn sentences(&self) -> Vec<String> {
        self.repositories
            .iter()
            .flat_map(|waits| waits.ask.growth().sentences())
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
/// every live workspace, or each named one.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when a named workspace has no record,
/// and the failure of a record that cannot be read.
fn selected_workspaces(store: &Store, selected: &Selected) -> Result<Vec<Workspace>, MxvFailure> {
    match selected {
        Selected::All => Ok(store
            .list()?
            .workspaces
            .into_iter()
            .filter(|workspace| workspace.state() == WorkspaceState::Live)
            .collect()),
        Selected::Named(names) => names
            .iter()
            .map(|name| {
                store.read(name)?.ok_or_else(|| MxvFailure::NotFound {
                    name: name.to_string(),
                })
            })
            .collect(),
    }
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
    let mut waiting = Waiting::default();
    for workspace in selected_workspaces(store, selected)? {
        let name = workspace.name.to_string();
        match ask_of(runs, store, &workspace, save_ids)? {
            Ok(None) => {}
            Ok(Some(ask)) => waiting.add(ask, name),
            Err(reason) => waiting.skipped.push(Skipped {
                workspace: name,
                reason,
            }),
        }
    }
    for waits in &mut waiting.repositories {
        waits.workspaces.sort();
    }
    waiting.repositories.sort_by(|left, right| {
        (left.ask.repository(), left.ask.paths()).cmp(&(right.ask.repository(), right.ask.paths()))
    });
    Ok(waiting)
}

/// Returns what the units of `workspace` ask for beyond its repository's
/// grant, `None` when the grant covers them or it has no manifest, or the
/// reason it is left out.
fn ask_of(
    runs: &Runs,
    store: &Store,
    workspace: &Workspace,
    save_ids: bool,
) -> Result<Result<Option<PermissionAsk>, String>, MxvFailure> {
    if let Err(unfinished) = refuse_unfinished(workspace, runs.mirrors()) {
        return Ok(Err(unfinished.to_string()));
    }
    let manifest = match workspace.manifest() {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(Ok(None)),
        Err(error) => return Ok(Err(error.to_string())),
    };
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
    Ok(match runs.granting(&id, workspace, &manifest, &[]) {
        Ok(Granting::Covered) => Ok(None),
        Ok(Granting::Asks(ask)) => Ok(Some(ask)),
        Ok(Granting::Unrunnable(unrunnable)) => Err(unrunnable.message),
        Ok(Granting::UnknownProcess(unit)) => {
            Err(format!("the manifest declares no unit named {unit}"))
        }
        Err(error) => Err(MxvFailure::from(error).to_string()),
    })
}
