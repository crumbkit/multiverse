//! What one checkout holds at one moment: its git state and its path list,
//! read before and after an archive moves it aside, and compared.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::archive::ArchivedCheckout;
use crate::archive::admit::{ArchivePlan, submodule_items};
use crate::backend::{Backend, Head, RefHolder, WipTrees};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::WorkspaceKind;
use crate::store;
use crate::workspaces::{CheckoutRemoval, Fate, Workspaces};

/// A checkout's git state and path list at one moment.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    /// What `HEAD` names.
    pub(super) head: Head,
    /// Each uncommitted change and untracked path.
    changed: Vec<String>,
    /// Each ignored path.
    ignored: Vec<String>,
    /// The commit of each stash entry.
    stashes: Vec<String>,
    /// The commits that only this checkout holds.
    unpushed: Vec<String>,
    /// What `git status` does not show, one item for each.
    concealed: Vec<String>,
    /// Each reference that the archive reads, with the object it names: a
    /// clone's every reference, and a worktree's per-worktree references.
    refs: Vec<String>,
    /// The trees of the index and of the working files, which the commits
    /// of the uncommitted work hold.
    wip: WipTrees,
    /// Each path below the checkout, outside `.git` and the disposable
    /// directories.
    paths: BTreeSet<String>,
    /// Each entry at the top level of a disposable directory, such as
    /// `target/debug`. The compare leaves these out, since a build may
    /// change them; [`Snapshot::late_disposable`] names the new ones.
    disposable: BTreeSet<String>,
}

impl Snapshot {
    /// Returns each entry at the top level of a disposable directory that
    /// `later` holds and this snapshot does not, which deleting the
    /// directory deletes with it.
    pub(super) fn late_disposable(&self, later: &Self) -> Vec<String> {
        later
            .disposable
            .difference(&self.disposable)
            .cloned()
            .collect()
    }

    /// Returns what differs between this snapshot and `later`, one sentence
    /// for each difference.
    pub(super) fn differences(&self, later: &Self) -> Vec<String> {
        let mut found = Vec::new();
        if self.head.commit != later.head.commit || self.head.branch != later.head.branch {
            found.push(format!(
                "HEAD moved from {:?} to {:?}",
                self.head.commit, later.head.commit
            ));
        }
        if self.wip != later.wip {
            found.push(format!(
                "the uncommitted work changed from the trees {} and {} to {} and {}",
                self.wip.index, self.wip.worktree, later.wip.index, later.wip.worktree
            ));
        }
        let lists = [
            ("change", &self.changed, &later.changed),
            ("ignored path", &self.ignored, &later.ignored),
            ("stash", &self.stashes, &later.stashes),
            ("commit", &self.unpushed, &later.unpushed),
            ("hidden work", &self.concealed, &later.concealed),
            ("reference", &self.refs, &later.refs),
        ];
        for (what, before, after) in lists {
            found.extend(
                after
                    .iter()
                    .filter(|item| !before.contains(item))
                    .map(|item| format!("new {what}: {}", in_quotes(item))),
            );
            found.extend(
                before
                    .iter()
                    .filter(|item| !after.contains(item))
                    .map(|item| format!("{what} is gone: {}", in_quotes(item))),
            );
        }
        found.extend(
            later
                .paths
                .difference(&self.paths)
                .map(|path| format!("new path: {}", in_quotes(path))),
        );
        found.extend(
            self.paths
                .difference(&later.paths)
                .map(|path| format!("path is gone: {}", in_quotes(path))),
        );
        found
    }
}

/// Adds to `paths` each path below `dir`, relative to `root`, other than
/// `.git` at the top, without following a symbolic link. A directory in
/// `skip`, which holds the disposable directories, is added itself and not
/// walked, so the compare notices a disposable directory that goes and
/// leaves what a build writes into one alone. The entries at the top level
/// of each such directory go in `inside`, so the archive can name an entry
/// that a process writes there after the measurement.
fn collect_paths(
    root: &Path,
    dir: &Path,
    skip: &BTreeSet<&str>,
    paths: &mut BTreeSet<String>,
    inside: &mut BTreeSet<String>,
) -> Result<(), Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    };
    for entry in store::read_dir(dir).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let path = entry.path();
        let Some(relative) = store::relative_entry(root, &path) else {
            continue;
        };
        let is_dir = entry.file_type().map_err(unreadable)?.is_dir();
        let disposable = skip.contains(relative.as_str());
        if is_dir && disposable {
            collect_top_level(root, &path, inside)?;
        } else if is_dir {
            collect_paths(root, &path, skip, paths, inside)?;
        }
        paths.insert(relative);
    }
    Ok(())
}

/// Adds to `inside` each entry at the top level of the disposable
/// directory `dir`, relative to `root`.
fn collect_top_level(root: &Path, dir: &Path, inside: &mut BTreeSet<String>) -> Result<(), Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    };
    for entry in store::read_dir(dir).map_err(unreadable)? {
        let path = entry.map_err(unreadable)?.path();
        let relative = path.strip_prefix(root).unwrap_or(&path);
        inside.insert(relative.to_string_lossy().into_owned());
    }
    Ok(())
}

impl<B: Backend> Workspaces<B> {
    /// Returns what each checkout that `confirmed` retires holds now, by
    /// folder, which later states of the checkout are compared with. The
    /// uncommitted work is read through `index`.
    pub(super) fn baselines(
        &self,
        confirmed: &ArchivePlan,
        index: &Path,
    ) -> Result<BTreeMap<String, Snapshot>, Error> {
        let mut found = BTreeMap::new();
        for planned in &confirmed.removal.checkouts {
            if planned.directory == Fate::Removed {
                found.insert(
                    planned.checkout.name.clone(),
                    self.snapshot(
                        confirmed.removal.workspace.kind,
                        &planned.checkout.path,
                        planned,
                        confirmed.left_out(&planned.checkout.name),
                        index,
                    )?,
                );
            }
        }
        Ok(found)
    }

    /// Reads the git state and the path list of a checkout at `dir`, which
    /// `planned` describes, reading the uncommitted work without
    /// `left_out` through `index`.
    pub(super) fn snapshot(
        &self,
        kind: WorkspaceKind,
        dir: &Path,
        planned: &CheckoutRemoval,
        left_out: &[String],
        index: &Path,
    ) -> Result<Snapshot, Error> {
        let mut head = self.backend.head(dir)?;
        // The top level is the directory itself, which moves.
        head.toplevel = None;
        let changes = self.backend.changes(dir)?;
        let concealed = self.backend.concealed(dir, &self.host)?;
        let mut hidden = concealed.nested.clone();
        hidden.extend(concealed.hidden.iter().map(|item| item.path.clone()));
        hidden.extend(
            submodule_items(dir, &concealed)
                .into_iter()
                .map(|(path, work)| format!("{path}: {work}")),
        );
        hidden.extend(concealed.unlisted.iter().cloned());
        hidden.extend(
            concealed
                .paused
                .iter()
                .map(|paused| format!("{}{:?}", paused.at, paused.operation)),
        );
        let own = RefHolder::Repository(dir);
        let (stashes, unpushed, refs) = if kind == WorkspaceKind::Clone {
            (
                self.backend.stashes(dir)?,
                self.backend.unpushed_commits(dir, &self.host)?,
                self.backend.refs_under(own, "refs/")?,
            )
        } else {
            (
                Vec::new(),
                Vec::new(),
                self.backend.refs_under(own, "refs/worktree/")?,
            )
        };
        let wip = self.backend.wip_trees(dir, index, left_out)?;
        let trimmed: Vec<&str> = planned
            .disposable
            .iter()
            .map(|path| path.trim_end_matches('/'))
            .collect();
        let skip: BTreeSet<&str> = trimmed.into_iter().collect();
        let mut paths = BTreeSet::new();
        let mut disposable = BTreeSet::new();
        collect_paths(dir, dir, &skip, &mut paths, &mut disposable)?;
        Ok(Snapshot {
            head,
            changed: changes.changed,
            ignored: changes.ignored,
            stashes,
            unpushed,
            concealed: hidden,
            refs: refs
                .into_iter()
                .map(|(name, object)| format!("{name} {object}"))
                .collect(),
            wip,
            paths,
            disposable,
        })
    }

    /// Returns what differs between the uncommitted work of the checkout
    /// at `dir`, whose snapshot is `moved`, and the commits that `archived`
    /// keeps of it, one sentence for each difference. A checkout without
    /// kept work must have none: its index and working files hold the tree
    /// of `HEAD`.
    pub(super) fn kept_work_differences(
        &self,
        dir: &Path,
        archived: &ArchivedCheckout,
        moved: &Snapshot,
    ) -> Result<Vec<String>, Error> {
        let (index, worktree) = match &archived.kept.wip {
            Some(wip) => (
                self.backend.tree_of(dir, &wip.index)?,
                self.backend.tree_of(dir, &wip.worktree)?,
            ),
            None => {
                let head = self.backend.tree_of(dir, &archived.commit)?;
                (head.clone(), head)
            }
        };
        let mut found = Vec::new();
        if moved.wip.index != index {
            found.push(format!(
                "the index holds the tree {}, and the archive kept {index}",
                moved.wip.index
            ));
        }
        if moved.wip.worktree != worktree {
            found.push(format!(
                "the working files hold the tree {}, and the archive kept {worktree}",
                moved.wip.worktree
            ));
        }
        Ok(found)
    }
}
