//! What a removal finds in the checkouts of a workspace, sorted by what it does
//! with it.

use super::concealed_work::count_apart;
use super::removal::count;
use super::untracked::count_held;
use super::{Allow, ApartCommits};
#[cfg(doc)]
use crate::backend::Backend;
use crate::backend::{HeldBy, HeldCommits, SubmoduleWork, Unread};
use crate::disposable::{DisposableSet, DisposableSource};
use crate::record::Checkout;

/// The changes and ignored paths of a workspace's checkouts, sorted by what
/// a removal does with them.
#[derive(Debug, Default)]
pub(super) struct Sorted {
    /// The uncommitted changes and untracked paths.
    pub(super) changes: Vec<String>,
    /// Whether one of `changes` is a submodule whose changes mxv does not read.
    pub(super) uncounted_submodule: bool,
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
#[derive(Default)]
#[must_use]
pub(super) struct Inside {
    /// The checkout's disposable paths, relative to it, without those of its
    /// submodules.
    pub(super) disposable: Vec<String>,
    /// The submodules that hold commits which [`Backend::unpushed_commits`]
    /// leaves out.
    pub(super) apart: Vec<SubmoduleWork>,
    /// The repositories that git does not track and that hold commits which no
    /// remote of theirs holds, and such submodules of a checkout that git cannot
    /// read.
    pub(super) repositories: Vec<HeldCommits>,
    /// Each part of the checkout that mxv cannot read.
    pub(super) unread: Vec<Unread>,
}

impl Inside {
    /// Reports whether a removal deletes a commit of `apart` or `repositories`,
    /// or mxv cannot tell.
    pub(super) const fn needs_leave(&self) -> bool {
        !self.apart.is_empty() || !self.repositories.is_empty() || !self.unread.is_empty()
    }

    /// Returns the number of the commits of `apart` and `repositories`.
    pub(super) fn count(&self) -> u32 {
        count_apart(&self.apart).saturating_add(count_held(&self.repositories))
    }

    /// Returns the commits of `apart` and `repositories`, one entry for each
    /// repository.
    pub(super) fn apart_commits(&self) -> Vec<ApartCommits> {
        let submodules = self.apart.iter().map(|work| ApartCommits {
            by: HeldBy::Submodule,
            path: work.path.clone(),
            files: work.files,
            commits: count(&work.commits),
        });
        let repositories = self.repositories.iter().map(|held| ApartCommits {
            by: held.by,
            path: held.path.clone(),
            files: held.files,
            commits: held.count(),
        });
        submodules.chain(repositories).collect()
    }
}

/// Puts `new` into `list` after its first `at` items, and counts them in `at`.
fn put(list: &mut Vec<String>, at: &mut usize, new: Vec<String>) {
    let added = new.len();
    list.splice(*at..*at, new);
    *at += added;
}

impl Sorted {
    /// Reports whether a removal with `allow` is refused for its `commits` commits,
    /// or for what mxv cannot read, when it needs `leave`. Without a commit, the
    /// refusal for changes comes first when it names a stash entry of a submodule.
    pub(super) const fn refuses(&self, allow: Allow, commits: u32, leave: bool) -> bool {
        let named = !allow.discard_changes && commits == 0 && self.stashes > 0;
        leave && !allow.delete_unmerged && !named
    }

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
