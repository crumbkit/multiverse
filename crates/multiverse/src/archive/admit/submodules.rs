//! What a checkout's submodules hold.

use std::path::Path;

use crate::backend::{Concealed, SubmoduleWork};
use crate::disposable::DisposableSet;

/// Returns the work of each submodule in `found`, of the checkout at
/// `checkout`, as the submodule and the work, one item for each.
/// An ignored path that the built-in disposable set names is a build's
/// output and does not count, unless it holds what a build does not make,
/// such as a repository.
pub(in crate::archive) fn submodule_items<'a>(
    checkout: &Path,
    found: &'a Concealed,
) -> Vec<(&'a SubmoduleWork, String)> {
    let disposable = DisposableSet::built_in();
    let mut items = Vec::new();
    for work in found.submodules.iter().chain(&found.orphaned) {
        let lists = [&work.changes.changed, &work.stashes, &work.commits];
        let root = checkout.join(&work.path);
        let ignored = work.changes.ignored.iter().filter(|path| {
            disposable.source(path).is_none() || crate::disk::keep_reason(&root, path).is_some()
        });
        let all = lists.into_iter().flatten().chain(ignored);
        items.extend(all.map(|item| (work, item.clone())));
    }
    items
}
