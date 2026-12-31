//! What a workspace held when the check whether its change merged began, and
//! whether it still holds the same right before its archive.

use std::collections::BTreeMap;

use phase::WorkspaceId;

use crate::backend::{Backend, Changes, Head};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::Workspace;
use crate::workspaces::Workspaces;

/// Returns why `changes`, those of the checkout in `folder`, keep its workspace,
/// or `None` when they do not.
pub(super) fn unmerged(folder: &str, changes: &Changes) -> Option<String> {
    let folder = in_quotes(&folder);
    if !changes.changed.is_empty() {
        return Some(format!("the checkout {folder} has uncommitted changes"));
    }
    let unread = changes.unread.first()?;
    Some(format!(
        "the checkout {folder} has {unread}, so mxv cannot tell whether it has uncommitted changes"
    ))
}

/// What each checkout of a workspace had checked out when the check whether
/// its change merged began, from [`Workspaces::merge_tips`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeTips {
    /// The workspace's stable id, or `None` for a record that had none.
    id: Option<WorkspaceId>,
    /// The branch and commit of each checkout, by its folder.
    heads: BTreeMap<String, Head>,
}

impl MergeTips {
    /// Reports whether the checkout in `folder` had checked out what `head`
    /// says.
    pub(super) fn holds(&self, folder: &str, head: &Head) -> bool {
        self.heads.get(folder) == Some(head)
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns what each checkout of `workspace` has checked out. A caller
    /// gives it to [`Workspaces::merge_verdict`] and then to the archive with
    /// [`VolumesAsked::while_merged`](crate::VolumesAsked::while_merged), so
    /// that a commit made during or after the check keeps the workspace.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading a checkout.
    pub fn merge_tips(&self, workspace: &Workspace) -> Result<MergeTips, Error> {
        let mut heads = BTreeMap::new();
        for checkout in &workspace.checkouts {
            heads.insert(checkout.name.clone(), self.backend.head(&checkout.path)?);
        }
        Ok(MergeTips {
            id: workspace.id.clone(),
            heads,
        })
    }

    /// Returns what changed in `workspace` since `tips` was read, or `None`
    /// when each checkout still has the same branch and commit checked out
    /// and holds neither uncommitted changes nor stashes. It runs only git
    /// commands that contact no other machine.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading a checkout.
    pub(crate) fn changed_since(
        &self,
        workspace: &Workspace,
        tips: &MergeTips,
    ) -> Result<Option<String>, Error> {
        // The first archive of a record without an id gives it one.
        let other = tips.id.is_some() && tips.id != workspace.id;
        if other || workspace.checkouts.len() != tips.heads.len() {
            return Ok(Some("it holds other checkouts now".to_owned()));
        }
        for checkout in &workspace.checkouts {
            let folder = in_quotes(&checkout.name);
            if !tips.holds(&checkout.name, &self.backend.head(&checkout.path)?) {
                return Ok(Some(format!(
                    "the checkout {folder} has another commit or branch checked out"
                )));
            }
            let changes = self.backend.changes(&checkout.path)?;
            if let Some(reason) = unmerged(&checkout.name, &changes) {
                return Ok(Some(reason));
            }
            if !self.backend.stashes(&checkout.path)?.is_empty() {
                return Ok(Some(format!("the checkout {folder} has stashes")));
            }
        }
        Ok(None)
    }
}
