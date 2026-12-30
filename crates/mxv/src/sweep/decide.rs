//! Decides whether the change of each of several workspaces has merged, up to
//! [`MOST_AT_ONCE`] workspaces at the same time.
//!
//! A decision contacts origin and GitHub, and changes nothing but origin's
//! references in the checkouts of its own workspace. What it returns decides
//! what is archived, so each workspace stays beside its own answer from the
//! start of the decision, and no answer is matched to a workspace afterwards.

use multiverse::{MergeTips, Workspace, WorkspaceKind, WorkspaceState};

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

/// What a sweep decided about the live workspaces.
pub(super) struct Verdicts {
    /// Each live workspace with whether its change has merged.
    pub(super) found: Vec<(Workspace, Decision)>,
    /// How many of them the sweep keeps because it had no time to check
    /// them.
    pub(super) unchecked: usize,
}

/// Returns what `verdict` says of each live workspace of `workspaces`, in
/// their order. It asks no more once `out_of_time` returns true, which it
/// calls right before each question, and it keeps the workspace `named`
/// without asking.
pub(super) fn decide(
    workspaces: Vec<Workspace>,
    named: Option<&str>,
    out_of_time: impl Fn() -> bool + Sync,
    verdict: impl Fn(&Workspace) -> Decision + Sync,
) -> Verdicts {
    let live = workspaces
        .into_iter()
        .filter(|workspace| workspace.state() == WorkspaceState::Live)
        .collect();
    let decided = judged(
        live,
        |workspace| workspace,
        |workspace| {
            if named == Some(workspace.name.as_str()) {
                Some(Decision::Kept("`mxv new` names it".to_owned()))
            } else if out_of_time() {
                None
            } else {
                Some(verdict(workspace))
            }
        },
    );
    let mut unchecked = 0;
    let found = decided
        .into_iter()
        .map(|(workspace, verdict)| {
            let verdict = verdict.unwrap_or_else(|| {
                unchecked += 1;
                Decision::Kept("mxv ran out of time to check it".to_owned())
            });
            (workspace, verdict)
        })
        .collect();
    Verdicts { found, unchecked }
}

/// Returns each of `items` with what `judge` says of its workspace, which
/// `workspace_of` returns, in the order of `items`.
///
/// The workspaces of git worktrees are judged one after another. Two of them
/// can share the person's repository, where two fetches at the same time
/// would compete for the same references and one would fail.
pub(crate) fn judged<T: Send, R: Send>(
    items: Vec<T>,
    workspace_of: impl Fn(&T) -> &Workspace + Sync,
    judge: impl Fn(&Workspace) -> R + Sync,
) -> Vec<(T, R)> {
    let mut groups: Vec<Vec<(usize, T)>> = Vec::new();
    let mut worktrees = None;
    for (place, item) in items.into_iter().enumerate() {
        let shares = workspace_of(&item).kind == WorkspaceKind::Worktree;
        match worktrees.and_then(|at: usize| groups.get_mut(at)) {
            Some(group) if shares => group.push((place, item)),
            _ => {
                if shares {
                    worktrees = Some(groups.len());
                }
                groups.push(vec![(place, item)]);
            }
        }
    }
    let answers = together(groups, MOST_AT_ONCE, |group| {
        let judge = |(place, item)| {
            let answer = judge(workspace_of(&item));
            (place, (item, answer))
        };
        group.into_iter().map(judge).collect::<Vec<_>>()
    });
    let mut answers: Vec<(usize, (T, R))> = answers.into_iter().flatten().collect();
    answers.sort_by_key(|(place, _)| *place);
    answers.into_iter().map(|(_, answer)| answer).collect()
}
