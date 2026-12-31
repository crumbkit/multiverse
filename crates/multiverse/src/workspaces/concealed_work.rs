//! The work of a checkout that `git status` does not show and that a removal
//! would delete: what its submodules hold, edits that an index hides, files
//! that git does not list, and paused operations.

use std::mem;

use super::plan_removal::Sorted;
use crate::archive::Unkeepable;
#[cfg(doc)]
use crate::backend::Backend;
use crate::backend::{Concealed, SubmoduleWork};
use crate::disposable::DisposableSet;
use crate::record::Checkout;

/// Returns `count` and the noun for that many, such as `1 commit`.
fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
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

/// Returns the sentence for the commits of the submodule that `named` names, or
/// `None` when it holds none or [`Backend::unpushed_commits`] of the checkout
/// counts them.
fn committed(named: &str, work: &SubmoduleWork) -> Option<String> {
    (work.apart && !work.commits.is_empty()).then(|| {
        format!(
            "{named} holds {} that no remote branch holds",
            counted(work.commits.len(), "commit", "commits")
        )
    })
}

/// Returns the work of `checkout`, whose directory exists, that
/// [`Backend::concealed`] finds and the checkout's own status does not
/// show. An ignored path of a submodule is sorted by `set` like one of the
/// checkout, by its path from the checkout, such as
/// `library/node_modules/`. Everything else is a change. The status already
/// shows a repository that git does not track.
pub(super) fn sort_concealed(
    checkout: &Checkout,
    set: &DisposableSet,
    mut found: Concealed,
) -> Sorted {
    let mut sorted = Sorted::default();
    found.nested.clear();
    let mut changes = Vec::new();
    for work in mem::take(&mut found.submodules) {
        let path = &work.path;
        let shown = work.changes.changed.iter();
        changes.extend(shown.map(|change| in_submodule(change, path)));
        for ignored in &work.changes.ignored {
            sorted.add_ignored(checkout, set, &format!("{path}/{ignored}"));
        }
        let named = format!("the submodule {path}");
        changes.extend(stashed(&named, &work));
        changes.extend(committed(&named, &work));
    }
    for work in mem::take(&mut found.orphaned) {
        let named = format!("the submodule {}, whose files are gone,", work.path);
        changes.extend(stashed(&named, &work));
        changes.extend(committed(&named, &work));
    }
    let named = |change: String| format!("{}: {change}", checkout.name);
    sorted.changes.extend(changes.into_iter().map(named));
    let mut rest = Unkeepable::default();
    rest.add_concealed(&checkout.name, &checkout.path, &found);
    sorted
        .changes
        .extend(rest.items.iter().map(ToString::to_string));
    sorted
}
