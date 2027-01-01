//! Decides whether the change of each of several workspaces has merged, up to
//! [`MOST_AT_ONCE`] workspaces at the same time.
//!
//! A decision contacts origin and GitHub, and changes nothing but origin's
//! references in the checkouts of its own workspace. What it returns decides
//! what is archived, so each workspace stays beside its own answer from the
//! start of the decision, and no answer is matched to a workspace afterwards.

use multiverse::{MergeTips, Workspace, WorkspaceState};

use crate::together::together;

#[cfg(test)]
mod tests;

/// How many workspaces mxv decides at the same time. A decision runs one git
/// or `gh` command at a time, so this is also the most origins that it
/// contacts at once, as many as the creation of a workspace contacts. The
/// other workspaces wait until one of these is decided.
const MOST_AT_ONCE: usize = 4;

/// Whether mxv archives a workspace because its change has merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The change has merged. The tips were read before the check began, and
    /// the archive keeps the workspace unless it still holds them, because
    /// the archive can come long after the check.
    Merged(MergeTips),
    /// The workspace stays, for the reason in a sentence.
    Kept(String),
    /// The workspace stays, because a step of the check failed, which the
    /// sentence says.
    Unchecked(String),
}

/// Returns what `verdict` says of each live workspace of `workspaces`, in
/// their order.
pub(super) fn decide(
    workspaces: Vec<Workspace>,
    verdict: impl Fn(&Workspace) -> Decision + Sync,
) -> Vec<(Workspace, Decision)> {
    let live = workspaces
        .into_iter()
        .filter(|workspace| workspace.state() == WorkspaceState::Live)
        .collect();
    judged(live, |workspace| workspace, verdict)
}

/// Returns each of `items` with what `judge` says of its workspace, which
/// `workspace_of` returns, in the order of `items`.
pub(crate) fn judged<T: Send, R: Send>(
    items: Vec<T>,
    workspace_of: impl Fn(&T) -> &Workspace + Sync,
    judge: impl Fn(&Workspace) -> R + Sync,
) -> Vec<(T, R)> {
    together(items, MOST_AT_ONCE, |item| {
        let answer = judge(workspace_of(&item));
        (item, answer)
    })
}
