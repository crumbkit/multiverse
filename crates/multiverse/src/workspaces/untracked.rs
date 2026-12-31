//! The commits of the repositories inside a checkout that git does not track,
//! which a removal of the checkout deletes.

use std::collections::BTreeSet;

use super::sorted::{Inside, Sorted};
use super::{Allow, Entry, Workspaces};
use crate::archive::named;
use crate::backend::{
    Backend, Changes, Concealed, HeldCommits, Repositories, RepositorySearch, Unread,
};
use crate::disposable::DisposableSet;
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};
use crate::store;

/// Where a checkout can hold repositories that git does not track.
#[derive(Debug, Default)]
struct Places {
    /// The folders to search.
    folders: BTreeSet<String>,
    /// The disposable folders, in which a repository needs no leave of its own.
    skip: BTreeSet<String>,
}

impl Places {
    /// Adds the folders that `changes`, the status of the checkout or of its
    /// submodule at `prefix`, names: each untracked one, and each ignored one
    /// that `set` does not make disposable.
    fn add(&mut self, prefix: &str, changes: &Changes, set: &DisposableSet) {
        let folder = |path: &str| path.ends_with('/').then(|| format!("{prefix}{path}"));
        let untracked = changes.changed.iter();
        let untracked = untracked.filter_map(|change| change.strip_prefix("?? "));
        self.folders.extend(untracked.filter_map(folder));
        for ignored in changes.ignored.iter().filter_map(|path| folder(path)) {
            if set.source(&ignored).is_some() {
                self.skip.insert(ignored);
            } else {
                self.folders.insert(ignored);
            }
        }
    }
}

/// Returns the number of the commits of `held`.
pub(super) fn count_held(held: &[HeldCommits]) -> u32 {
    held.iter()
        .fold(0_u32, |sum, one| sum.saturating_add(one.count()))
}

/// Returns a warning for each part of `checkout` that the removal deletes
/// although mxv cannot tell which commits go: each of `unread`, but for a
/// submodule that git cannot read, whose warning gives git's reason.
pub(super) fn unread_warnings(checkout: &Checkout, unread: &[Unread]) -> Vec<String> {
    let unread = unread.iter().filter(|one| **one != Unread::Submodule);
    unread
        .map(|one| {
            format!(
                "mxv cannot tell which commits of the checkout {} the removal deletes, because it has {one}",
                in_quotes(&checkout.name)
            )
        })
        .collect()
}

/// Returns the warning that the removal deletes the commits of `held`, the
/// repositories of `checkout` that git does not track, or `None` without any.
pub(super) fn repository_warning(checkout: &Checkout, held: &[HeldCommits]) -> Option<String> {
    let texts: Vec<String> = held.iter().flat_map(HeldCommits::texts).collect();
    (!texts.is_empty()).then(|| {
        format!(
            "the removal deletes commits of the checkout {} that no remote holds, in repositories that git does not track: {}",
            in_quotes(&checkout.name),
            named(&texts)
        )
    })
}

impl<B: Backend> Workspaces<B> {
    /// Returns the repositories of `checkout`, a checkout of `workspace`, that
    /// git does not track, in the folders that `changes`, the status of the
    /// checkout, and `concealed` name. It starts no command when they name none.
    pub(crate) fn untracked_repositories(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        changes: &Changes,
        set: &DisposableSet,
        concealed: &Concealed,
    ) -> Result<Repositories, Error> {
        let mut places = Places::default();
        places.add("", changes, set);
        for submodule in &concealed.submodules {
            places.add(&format!("{}/", submodule.path), &submodule.changes, set);
        }
        places.folders.extend(concealed.folders.iter().cloned());
        let mut known = concealed.git_dirs.clone();
        known.extend(concealed.orphaned.iter().map(|work| work.dir.clone()));
        self.backend.untracked_repositories(RepositorySearch {
            workspace: &workspace.path,
            checkout: &checkout.path,
            folders: &places.folders,
            skip: &places.skip,
            known: &known,
        })
    }

    /// Returns the repositories in every folder of `checkout`, a checkout of
    /// `workspace` whose own repository git cannot read, so no status names the
    /// folders.
    pub(super) fn repositories_anywhere(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
    ) -> Result<Repositories, Error> {
        let mut folders = BTreeSet::new();
        let unreadable = |source| Error::Inaccessible {
            path: checkout.path.clone(),
            source,
        };
        for entry in store::read_dir(&checkout.path).map_err(unreadable)? {
            let name = entry.map_err(unreadable)?.file_name();
            let folder = Entry::at(&checkout.path.join(&name))? == Entry::Present;
            if folder && name != ".git" {
                folders.insert(name.to_string_lossy().into_owned());
            }
        }
        self.backend.untracked_repositories(RepositorySearch {
            workspace: &workspace.path,
            checkout: &checkout.path,
            folders: &folders,
            skip: &BTreeSet::new(),
            known: &BTreeSet::new(),
        })
    }

    /// Returns what the worktree `checkout` of `workspace`, which has
    /// lost its `.git` file, holds beside its files: the commits of repositories
    /// that git does not track. It adds a warning to `sorted` when `allow` permits
    /// deleting them.
    pub(super) fn inside_partial(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Inside, Error> {
        let Repositories { held, unread } = self.repositories_anywhere(workspace, checkout)?;
        let inside = Inside {
            repositories: held,
            unread,
            ..Inside::default()
        };
        self.warn_of_commits(checkout, allow, &inside, sorted)?;
        Ok(inside)
    }

    /// Returns the commits of the submodules and the repositories of `inside`.
    pub(super) fn held_inside(&self, inside: &Inside) -> Result<Vec<HeldCommits>, Error> {
        let mut held = self.backend.held_commits(None, &inside.apart, &self.host)?;
        held.extend(inside.repositories.iter().cloned());
        Ok(held)
    }

    /// Adds a warning to `sorted` for the commits of the submodules and one for
    /// those of the repositories that the removal of `checkout` deletes besides
    /// its own, and one for each part of it that mxv cannot read, when `allow`
    /// permits deleting commits.
    pub(super) fn warn_of_commits(
        &self,
        checkout: &Checkout,
        allow: Allow,
        inside: &Inside,
        sorted: &mut Sorted,
    ) -> Result<(), Error> {
        if !allow.delete_unmerged {
            return Ok(());
        }
        if !inside.apart.is_empty() {
            let held = self.backend.held_commits(None, &inside.apart, &self.host)?;
            let held: Vec<String> = held.iter().flat_map(HeldCommits::texts).collect();
            sorted.warnings.push(format!(
                "the removal deletes commits of the checkout {} that origin does not hold: {}",
                in_quotes(&checkout.name),
                named(&held)
            ));
        }
        let warning = repository_warning(checkout, &inside.repositories);
        sorted.warnings.extend(warning);
        let warnings = unread_warnings(checkout, &inside.unread);
        sorted.warnings.extend(warnings);
        Ok(())
    }
}
