//! What a removal finds in the checkouts of a workspace, sorted by what it does
//! with it.

use crate::disposable::{DisposableSet, DisposableSource};
use crate::record::Checkout;

/// The changes and ignored paths of a workspace's checkouts, sorted by what
/// a removal does with them.
#[derive(Debug, Default)]
pub(super) struct Sorted {
    /// The uncommitted changes and untracked paths.
    pub(super) changes: Vec<String>,
    /// The ignored paths outside the disposable set.
    pub(super) ignored: Vec<String>,
    /// The disposable paths.
    pub(super) disposables: Vec<String>,
    /// Why a checkout's disposable set holds fewer globs than its manifest
    /// declares.
    pub(super) warnings: Vec<String>,
    /// The disposable paths that only the manifest makes disposable.
    pub(super) manifest: Vec<String>,
}

impl Sorted {
    /// Adds `path`, an ignored path relative to `checkout`, as `set` sorts it,
    /// and returns whether it is disposable. A directory that holds a `.git`
    /// entry may hold a repository with unpushed work, so it is never deleted
    /// ahead of the checkout itself.
    pub(super) fn add_ignored(
        &mut self,
        checkout: &Checkout,
        set: &DisposableSet,
        path: &str,
    ) -> bool {
        let named = format!("{}: {path}", checkout.name);
        let source = set.source(path);
        if source.is_none() || crate::disk::keep_reason(&checkout.path, path).is_some() {
            self.ignored.push(named);
            return false;
        }
        if source == Some(DisposableSource::Manifest) {
            self.manifest.push(named.clone());
        }
        self.disposables.push(named);
        true
    }
}
