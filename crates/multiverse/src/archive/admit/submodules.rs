//! What a checkout's submodules hold.

use std::path::Path;

use crate::backend::Concealed;
use crate::disposable::DisposableSet;

/// Returns the work of each submodule in `found`, of the checkout at
/// `checkout`, as the submodule's path and the work, one item for each.
/// An ignored path that the built-in disposable set names is a build's
/// output and does not count, unless it holds what a build does not make,
/// such as a repository. A commit that only another reference of a
/// submodule's git directory keeps counts as work of `.git/modules`.
pub(in crate::archive) fn submodule_items(
    checkout: &Path,
    found: &Concealed,
) -> Vec<(String, String)> {
    let disposable = DisposableSet::built_in();
    let mut items = Vec::new();
    for work in found.submodules.iter().chain(&found.orphaned) {
        let lists = [&work.changes.changed, &work.stashes, &work.commits];
        let root = checkout.join(&work.path);
        let ignored = work.changes.ignored.iter().filter(|path| {
            disposable.source(path).is_none() || crate::disk::keep_reason(&root, path).is_some()
        });
        items.extend(
            lists
                .into_iter()
                .flatten()
                .chain(ignored)
                .map(|item| (work.path.clone(), item.clone())),
        );
    }
    items.extend(
        found
            .module_referenced
            .iter()
            .map(|item| (".git/modules".to_owned(), item.clone())),
    );
    items
}
