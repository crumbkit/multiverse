//! Rebuilding each checkout of an archived workspace at its archived commit,
//! with the git state and the files that the archive kept.

use std::path::Path;

use crate::address::{Address, ChosenBy};
use crate::archive::ignored::{self, IgnoredRefusal};
use crate::archive::{
    Archive, ArchivedCheckout, Archives, Kept, KeptRef, PortChange, PutBack, RECORD_FILE,
    RestoreRefusal, root,
};
use crate::backend::{Backend, WipCommits};
use crate::error::Error;
use crate::record::{Checkout, Workspace};
use crate::repo_url::{GitRemote, RepoUrl};
use crate::runs::Runs;
use crate::store::Created;
use crate::workspaces::{CloneStart, MadeSoFar, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Makes the workspace's directory and checkouts, writes the ignored
    /// files back, puts back what the archive kept of each checkout into
    /// `put_back`, writes the root files and the workspace's record, and
    /// returns the ports that changed. It returns the refusal when an
    /// ignored entry is damaged, and `force` is not set, or its path is
    /// taken, and [`RestoreRefusal::NameTaken`] when another record took the
    /// name first. A forced restore adds each damaged entry to `lost`.
    #[expect(
        clippy::too_many_arguments,
        reason = "the rebuild fills the three lists that the outcome reports"
    )]
    pub(super) fn rebuild(
        &self,
        archives: &Archives,
        archive: &Archive,
        force: bool,
        workspace: &mut Workspace,
        made: &mut MadeSoFar,
        put_back: &mut Vec<PutBack>,
        lost: &mut Vec<String>,
        runs: &Runs,
    ) -> Result<Result<Vec<PortChange>, RestoreRefusal>, Error> {
        let unwritable = |path: &Path| {
            let path = path.to_path_buf();
            move |source| Error::Unwritable { path, source }
        };
        if let Some(parent) = archive.path.parent() {
            std::fs::create_dir_all(parent).map_err(unwritable(parent))?;
        }
        self.mark(archives, &archive.name, Some(made))?;
        std::fs::create_dir(&archive.path).map_err(unwritable(&archive.path))?;
        made.directory = true;
        self.mark(archives, &archive.name, Some(made))?;
        (self.checkpoint)("directory")?;
        for (checkout, archived) in workspace.checkouts.iter_mut().zip(&archive.checkouts) {
            // The mark names the clone this checkout is about to make.
            let mut ahead = made.clone();
            ahead.clones += 1;
            self.mark(archives, &archive.name, Some(&ahead))?;
            self.rebuild_clone(checkout, archived, made)?;
            (self.checkpoint)(&format!("checkout:{}", checkout.name))?;
        }
        for (checkout, archived) in workspace.checkouts.iter().zip(&archive.checkouts) {
            if let Some(wip) = &archived.kept.wip {
                self.backend.apply_wip(
                    &checkout.path,
                    &WipCommits {
                        index: wip.index.clone(),
                        worktree: wip.worktree.clone(),
                    },
                )?;
            }
        }
        (self.checkpoint)("apply")?;
        // The ignored files come after the checkouts and the uncommitted
        // work, so a path that the rebuilt checkout holds is found and
        // refused rather than written over.
        let mut written = Vec::new();
        if !archive.ignored.is_empty() {
            let data = archives.data_of(&archive.id);
            let checkouts: Vec<(&str, &Path)> = workspace
                .checkouts
                .iter()
                .map(|checkout| (checkout.name.as_str(), checkout.path.as_path()))
                .collect();
            match ignored::restore(&data, &archive.ignored, &checkouts, force)? {
                Ok(restored) => {
                    written = restored.written;
                    lost.extend(restored.lost);
                }
                Err(IgnoredRefusal::Damaged(paths)) => {
                    return Ok(Err(RestoreRefusal::IgnoredDamaged { paths }));
                }
                Err(IgnoredRefusal::Taken(paths)) => {
                    return Ok(Err(RestoreRefusal::IgnoredTaken { paths }));
                }
            }
        }
        (self.checkpoint)("ignored")?;
        for (checkout, archived) in workspace.checkouts.iter().zip(&archive.checkouts) {
            let record = archives.dir_of(&archive.name).join(RECORD_FILE);
            let mut kept = self.put_back_kept(&record, checkout, &archived.kept)?;
            kept.ignored = written
                .iter()
                .filter(|path| folder_of(path) == checkout.name)
                .cloned()
                .collect();
            put_back.push(kept);
        }
        (self.checkpoint)("kept")?;
        made.agents = true;
        made.manifest = archive.manifest.is_some();
        made.marker = true;
        self.mark(archives, &archive.name, Some(made))?;
        self.write_agents(workspace)?;
        root::write_back(archives, archive, &archive.path, &workspace.manifest_file())?;
        (self.checkpoint)("root")?;
        // The archive leaves the marker out, so the run writes it again,
        // after the root entries in case an older archive holds one.
        self.write_marker(workspace, made)?;
        let ports = runs.restored_ports(workspace, &self.store, |workspace, store| {
            Ok(store.create(workspace)? == Created::Written)
        })?;
        Ok(ports.ok_or_else(|| RestoreRefusal::NameTaken {
            path: archive.path.clone(),
            record: true,
        }))
    }

    /// Makes the clone of `checkout` at its archived commit, through the
    /// code that `mxv new` makes a clone with.
    fn rebuild_clone(
        &self,
        checkout: &mut Checkout,
        archived: &ArchivedCheckout,
        made: &mut MadeSoFar,
    ) -> Result<(), Error> {
        // A clone starts with its mirror's path as a placeholder origin
        // when the archived clone had none, and loses it below.
        let origin = archived
            .origin
            .as_ref()
            .and_then(|origin| origin.url().ok())
            .cloned()
            .unwrap_or_else(|| RepoUrl::Local {
                scheme: None,
                path: archived.pin_repository().to_path_buf(),
            });
        let start = if archived.detached {
            CloneStart::Detached(&archived.commit)
        } else {
            CloneStart::Pinned(&archived.commit)
        };
        let origin = Address {
            url: GitRemote::from(origin),
            chosen_by: ChosenBy::Committed,
        };
        self.make_clone_at(checkout, &origin, start, false, &mut made.clones)?;
        if archived.origin.is_none() {
            self.backend.remove_origin(&checkout.path)?;
        }
        if let Some(tracked) = archived.upstream.as_ref().filter(|_| !archived.detached) {
            let remote = archived.upstream_remote.as_deref().unwrap_or("origin");
            self.backend
                .set_upstream(&checkout.path, &checkout.branch, remote, tracked)?;
        }
        Ok(())
    }

    /// Puts back what `kept` holds into `checkout`, whose uncommitted work is
    /// back already, and returns what it put back. A clone's references go
    /// with the clone, so a reference that the clone already holds, such as a
    /// branch that the clone started with, takes the kept value. `record` is
    /// the archive's record, which a kept reference that cannot be made is
    /// reported against; `read_record` refuses such a record, so a record that
    /// was read never fails so.
    fn put_back_kept(
        &self,
        record: &Path,
        checkout: &Checkout,
        kept: &Kept,
    ) -> Result<PutBack, Error> {
        let path = &checkout.path;
        let mut put_back = PutBack {
            folder: checkout.name.clone(),
            stashes: kept.stashes.len(),
            branches: kept.branches.keys().cloned().collect(),
            tags: kept.tags.keys().cloned().collect(),
            worktree: kept.worktree.keys().cloned().collect(),
            ..PutBack::default()
        };
        if kept.wip.is_some() {
            for change in self.backend.changes(path)?.changed {
                let mut marks = change.chars();
                let (staged, unstaged) = (marks.next(), marks.next());
                if staged == Some('?') {
                    put_back.untracked += 1;
                    continue;
                }
                put_back.staged += usize::from(staged.is_some_and(|mark| mark != ' '));
                put_back.unstaged += usize::from(unstaged.is_some_and(|mark| mark != ' '));
            }
        }
        // `stash store` makes each entry the newest, so the oldest goes
        // first and the stash list reads as it did.
        for stash in &kept.stashes {
            self.backend
                .store_stash(path, &stash.commit, &stash.message)?;
        }
        let named = [
            ("refs/heads/", &kept.branches),
            ("refs/tags/", &kept.tags),
            ("refs/worktree/", &kept.worktree),
        ];
        for (prefix, names) in named {
            for (name, object) in names {
                self.backend
                    .write_ref(path, &format!("{prefix}{name}"), object)?;
            }
        }
        for commit in &kept.orphans {
            let kept_ref = KeptRef::of_commit(commit).map_err(|reason| Error::CorruptRecord {
                path: record.to_path_buf(),
                source: serde::de::Error::custom(reason),
            })?;
            let reference = kept_ref.as_str().to_owned();
            let _ = self.backend.create_ref(path, &reference, commit)?;
            put_back.kept.push(reference);
        }
        put_back.submodules = self.backend.submodule_paths(path)?;
        Ok(put_back)
    }
}

/// Returns the checkout's folder of the archived path `path`, such as `app`
/// of `app/.env`.
fn folder_of(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}
