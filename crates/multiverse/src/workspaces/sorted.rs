//! What a removal finds in the checkouts of a workspace, sorted by what it does
//! with it.

#[cfg(doc)]
use crate::backend::Backend;
use crate::backend::SubmoduleWork;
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
    /// Whether the plan is for an archive, which reads what the submodules hold
    /// by itself, so the plan does not look for it.
    pub(super) for_archive: bool,
    /// How many of `changes`, at the front, are stash entries of submodules.
    pub(super) stashes: usize,
    /// How many of `changes`, and of `ignored`, each at the front, git's status
    /// of the checkout does not show. The stash entries are among them.
    pub(super) unseen: (usize, usize),
}

/// What the reading of one checkout found beside what it added to [`Sorted`].
/// Each reader takes it apart by all of its fields, so none is left out.
#[must_use]
pub(super) struct Inside {
    /// The checkout's disposable paths, relative to it, without those of its
    /// submodules.
    pub(super) disposable: Vec<String>,
    /// The submodules that hold commits which [`Backend::unpushed_commits`]
    /// leaves out.
    pub(super) apart: Vec<SubmoduleWork>,
    /// Whether git cannot read a submodule.
    pub(super) unread: bool,
}

/// Puts `new` into `list` after its first `at` items, and counts them in `at`.
fn put(list: &mut Vec<String>, at: &mut usize, new: Vec<String>) {
    let added = new.len();
    list.splice(*at..*at, new);
    *at += added;
}

impl Sorted {
    /// Adds `unseen`, the work of a checkout that git's status does not show.
    /// Its changes and ignored paths go before those that the status shows,
    /// because a refusal names only the first ones, and the stash entries go
    /// before all of them.
    pub(super) fn add_unseen(&mut self, mut unseen: Self) {
        let rest = unseen.changes.split_off(unseen.stashes);
        self.unseen.0 += unseen.stashes;
        put(&mut self.changes, &mut self.stashes, unseen.changes);
        put(&mut self.changes, &mut self.unseen.0, rest);
        put(&mut self.ignored, &mut self.unseen.1, unseen.ignored);
        self.disposables.extend(unseen.disposables);
        self.manifest.extend(unseen.manifest);
    }

    /// Adds `path`, an ignored path relative to `checkout`, as `set` sorts it,
    /// and returns whether it is disposable. A directory that holds a `.git`
    /// entry may hold a repository with unpushed work, so it is never deleted
    /// without the caller's leave.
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
