//! The work of a checkout that `git status` does not show and that a removal
//! would delete: what its submodules hold, edits that an index hides, files
//! that git does not list, and paused operations.

use std::mem;

use super::removal::count;
use super::sorted::Sorted;
use super::{Allow, RemovalPlan, Workspaces};
use crate::archive::Unkeepable;
use crate::backend::{Backend, Concealed, SubmoduleWork};
use crate::disposable::DisposableSet;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::Checkout;

/// Returns `number` and the noun for that many, such as `1 commit`.
fn counted(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// Returns `change`, an entry of the status of the submodule at `submodule`,
/// such as ` M book.txt`, with its path relative to the checkout around the
/// submodule, such as ` M library/book.txt`.
fn in_submodule(change: &str, submodule: &str) -> String {
    match change.split_at_checked(3) {
        Some((letters, path)) => format!("{letters}{submodule}/{path}"),
        None => format!("{submodule}: {change}"),
    }
}

/// Returns the sentence for the stash entries of the submodule that `named`
/// names, or `None` when it holds none.
fn stashed(named: &str, work: &SubmoduleWork) -> Option<String> {
    (!work.stashes.is_empty()).then(|| {
        format!(
            "{named} holds {}",
            counted(work.stashes.len(), "stash entry", "stash entries")
        )
    })
}

/// Returns the number of the commits of `apart`.
pub(super) fn count_apart(apart: &[SubmoduleWork]) -> u32 {
    apart
        .iter()
        .fold(0_u32, |sum, work| sum.saturating_add(count(&work.commits)))
}

/// Returns the submodules of `found` that hold commits which
/// [`Backend::unpushed_commits`] leaves out.
pub(super) fn apart_of(found: Concealed) -> Vec<SubmoduleWork> {
    let works = found.submodules.into_iter().chain(found.orphaned);
    works.filter(SubmoduleWork::holds_apart).collect()
}

/// Returns the work of `checkout`, whose directory exists, that
/// [`Backend::concealed`] finds and the checkout's own status does not
/// show. An ignored path of a submodule is sorted by `set` like one of the
/// checkout, by its path from the checkout, such as
/// `library/node_modules/`. Everything else is a change, the stash entries of
/// the submodules first. The status already shows a repository that git does not
/// track. It also returns the submodules that hold commits which
/// [`Backend::unpushed_commits`] leaves out, for which the caller has an answer
/// of its own.
pub(super) fn sort_concealed(
    checkout: &Checkout,
    set: &DisposableSet,
    mut found: Concealed,
) -> (Sorted, Vec<SubmoduleWork>) {
    let mut sorted = Sorted::default();
    found.nested.clear();
    let (mut stashes, mut changes, mut apart) = (Vec::new(), Vec::new(), Vec::new());
    for work in mem::take(&mut found.submodules) {
        let path = &work.path;
        let shown = work.changes.changed.iter();
        changes.extend(shown.map(|change| in_submodule(change, path)));
        for ignored in &work.changes.ignored {
            sorted.add_ignored(checkout, set, &format!("{path}/{ignored}"));
        }
        stashes.extend(stashed(&format!("the submodule {path}"), &work));
        apart.extend(Some(work).filter(SubmoduleWork::holds_apart));
    }
    for work in mem::take(&mut found.orphaned) {
        let named = format!("the submodule {}{},", work.path, work.files.clause());
        stashes.extend(stashed(&named, &work));
        apart.extend(Some(work).filter(SubmoduleWork::holds_apart));
    }
    let named = |change: String| format!("{}: {change}", checkout.name);
    sorted.stashes = stashes.len();
    let first = stashes.into_iter().chain(changes);
    sorted.changes.extend(first.map(named));
    let mut rest = Unkeepable::default();
    rest.add_concealed(&checkout.name, &checkout.path, &found);
    sorted
        .changes
        .extend(rest.items.iter().map(ToString::to_string));
    (sorted, apart)
}

impl<B: Backend> Workspaces<B> {
    /// Plans the removal of the workspace `name` for an archive, allowing
    /// everything. The plan does not look for the commits of a submodule that
    /// [`Backend::unpushed_commits`] leaves out, because an archive refuses for
    /// them by itself.
    pub(crate) fn plan_for_archive(&self, name: &WorkspaceName) -> Result<RemovalPlan, Error> {
        let allow = Allow {
            discard_changes: true,
            delete_unmerged: true,
        };
        self.plan_with(name, allow, true)
    }

    /// Returns what git's status does not show in `checkout`, for
    /// [`sort_concealed`]. When `allow` permits discarding changes, it returns
    /// only what
    /// [`FindsRewritten::apart_commits`](crate::backend::FindsRewritten::apart_commits)
    /// reads. It reads nothing when `for_archive` is set.
    pub(super) fn read_inside(
        &self,
        checkout: &Checkout,
        allow: Allow,
        for_archive: bool,
    ) -> Result<Option<Concealed>, Error> {
        if for_archive {
            return Ok(None);
        }
        if allow.discard_changes {
            let apart = self.backend.apart_commits(&checkout.path, &self.host)?;
            return Ok(Some(apart));
        }
        let concealed = self.backend.concealed(&checkout.path, &self.host)?;
        Ok(Some(concealed))
    }
}
