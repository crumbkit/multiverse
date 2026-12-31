//! What an `add` that stopped left in the folder of its checkout, and
//! whether that holds work of its own.

use std::path::Path;

use super::concealed_work::sort_concealed;
use super::sorted::{Inside, Sorted};
use super::{Allow, Entry, Workspaces};
use crate::backend::Backend;
use crate::disposable::DisposableSet;
use crate::error::Error;
use crate::printable::each_in_quotes;
use crate::record::{Checkout, Workspace};
use crate::store;

/// What the directory of an unfinished checkout holds when `add` resumes
/// it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Leftover {
    /// Nothing is at the path, so the run clones afresh.
    Absent,
    /// A clone that stopped before it reached the checkout's branch, and
    /// that holds no commit or stash of its own, or a directory that holds
    /// nothing but `.git`. The run deletes it and clones afresh.
    Debris,
    /// A clone of its own on the checkout's branch, at this commit, that
    /// tracks the origin's branch exactly when the run starts on one. Only
    /// the record's commit and `AGENTS.md` were left, so the run keeps it.
    Finished(String),
    /// Something that mxv does not delete, with the reason.
    Kept(String),
}

impl<B: Backend> Workspaces<B> {
    /// Returns what work the clone of `checkout`, a checkout of
    /// `workspace`, holds that deleting it would lose, in a sentence, or
    /// `None` when it holds none: a stash, a commit that origin lacks, also
    /// in a submodule wherever its git directory lies, a commit of a repository
    /// that git does not track which no remote of it holds, work
    /// that git's status does not show, such as a stash of a submodule, and,
    /// when `tree` is set, an uncommitted change, an untracked path, or an
    /// ignored path outside the checkout's disposable set, such as `.env`,
    /// as `mxv remove` counts them. A clone whose work mxv cannot read
    /// counts as holding work.
    pub(super) fn work_in(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        tree: bool,
    ) -> Option<String> {
        let path = &checkout.path;
        let unknown = || Some("mxv cannot tell whether the clone holds work of its own".to_owned());
        let Ok(stashes) = self.backend.stashes(path) else {
            return unknown();
        };
        if !stashes.is_empty() {
            return Some(format!("the clone holds {} stash entries", stashes.len()));
        }
        let Ok(unpushed) = self.backend.unpushed_commits(path, &self.host) else {
            return unknown();
        };
        if !unpushed.is_empty() {
            return Some(format!(
                "the clone holds {} commits that origin does not",
                unpushed.len()
            ));
        }
        let mut sorted = Sorted::default();
        let read = if tree {
            self.sort(workspace, checkout, Allow::default(), &mut sorted)
        } else {
            let concealed = self.backend.concealed(&checkout.path, &self.host);
            concealed.map(|found| {
                // The clone holds nothing but `.git`, so no folder of it can
                // hold another repository.
                let unread = found.unread.clone();
                let (found, apart) = sort_concealed(checkout, &DisposableSet::built_in(), found);
                sorted = found;
                Inside {
                    apart,
                    unread,
                    ..Inside::default()
                }
            })
        };
        let Ok(Inside {
            disposable: _,
            apart,
            repositories,
            unread,
        }) = read
        else {
            return unknown();
        };
        if !unread.is_empty() {
            return unknown();
        }
        if !apart.is_empty() {
            let paths: Vec<String> = apart.into_iter().map(|work| work.path).collect();
            return Some(format!(
                "the clone holds commits that origin does not in its submodules: {}",
                each_in_quotes(&paths, ", ")
            ));
        }
        if !repositories.is_empty() {
            let paths: Vec<String> = repositories.into_iter().map(|held| held.path).collect();
            return Some(format!(
                "the clone holds commits that no remote holds in repositories that git does not track: {}",
                each_in_quotes(&paths, ", ")
            ));
        }
        if !sorted.changes.is_empty() {
            return Some(format!(
                "the clone holds uncommitted changes or untracked paths: {}",
                each_in_quotes(&sorted.changes, ", ")
            ));
        }
        if !sorted.ignored.is_empty() {
            return Some(format!(
                "the clone holds ignored paths outside its disposable set: {}",
                each_in_quotes(&sorted.ignored, ", ")
            ));
        }
        None
    }

    /// Returns the head of `path` when git reads `path` as a repository of
    /// its own, whose top level is `path` itself, and `None` otherwise.
    pub(super) fn own_head(&self, path: &Path) -> Option<crate::backend::Head> {
        let head = self.backend.head(path).ok()?;
        let toplevel = head.toplevel.as_deref()?.canonicalize().ok()?;
        (toplevel == path.canonicalize().ok()?).then_some(head)
    }

    /// Reports whether the branch of the clone of `checkout` has an upstream.
    /// A clone whose configuration git cannot read has none.
    fn tracks_origin(&self, checkout: &Checkout) -> bool {
        self.backend
            .upstream(&checkout.path, &checkout.branch)
            .is_ok_and(|upstream| upstream.is_some())
    }

    /// Returns what the directory of `checkout`, an unfinished checkout of
    /// `workspace` that `add` resumes, holds. A directory that holds
    /// nothing but `.git`, and in which git finds no clone of its own, is
    /// debris. A clone on the checkout's branch is finished when it tracks
    /// that branch of the origin exactly when `tracks` says that the `add`
    /// starts on an existing branch, because the workspace's name can be the
    /// name of such a branch too. A removal starts nothing and gives `None`.
    /// Any other clone of its own is debris only when
    /// it holds no work, as [`Workspaces::work_in`] finds it; a clone that
    /// holds nothing but `.git` never checked out a file, so only what its
    /// git directory holds counts. Resuming therefore never deletes work
    /// that someone did in the directory after the run stopped. Anything
    /// else is kept.
    pub(super) fn leftover(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        tracks: Option<bool>,
    ) -> Result<Leftover, Error> {
        let path = &checkout.path;
        match Entry::at(path)? {
            Entry::Absent => return Ok(Leftover::Absent),
            Entry::Link => {
                return Ok(Leftover::Kept(
                    "a symbolic link is at the checkout's path".to_owned(),
                ));
            }
            Entry::Present => {}
        }
        let Ok(entries) = store::read_dir(path) else {
            return Ok(Leftover::Kept(
                "something other than a directory that mxv can read is at the checkout's path"
                    .to_owned(),
            ));
        };
        let only_git = entries.flatten().all(|entry| entry.file_name() == ".git");
        let head = match self.own_head(path) {
            Some(head) => head,
            None if only_git => return Ok(Leftover::Debris),
            None => {
                return Ok(Leftover::Kept(
                    "the directory holds files and is not a git clone of its own".to_owned(),
                ));
            }
        };
        if head.branch.as_deref() == Some(checkout.branch.as_str())
            && let Some(commit) = head.commit
            && tracks.is_none_or(|tracks| self.tracks_origin(checkout) == tracks)
        {
            return Ok(Leftover::Finished(commit));
        }
        Ok(match self.work_in(workspace, checkout, !only_git) {
            Some(work) => Leftover::Kept(work),
            None => Leftover::Debris,
        })
    }
}
