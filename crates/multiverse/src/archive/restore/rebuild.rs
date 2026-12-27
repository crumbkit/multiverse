//! Rebuilding each checkout of an archived workspace at its archived commit,
//! with the git state and the files that the archive kept.

use std::path::Path;

use crate::address::{Address, ChosenBy};
use crate::archive::ignored::{self, IgnoredRefusal};
use crate::archive::{
    Archive, ArchivedCheckout, Archives, Kept, KeptRef, PortChange, PutBack, RECORD_FILE,
    RestoreRefusal, host_files, root,
};
use crate::backend::{Backend, RefHolder, WipCommits};
use crate::error::Error;
use crate::record::{Checkout, Workspace, WorkspaceKind};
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
            // The mark names what this checkout is about to make: its
            // clone, or the branch that its worktree creates.
            let mut ahead = made.clone();
            if archive.kind == WorkspaceKind::Clone {
                ahead.clones += 1;
            } else {
                ahead
                    .branches
                    .push(self.branch_to_create(checkout, archived)?);
            }
            self.mark(archives, &archive.name, Some(&ahead))?;
            if archive.kind == WorkspaceKind::Clone {
                self.rebuild_clone(checkout, archived, made)?;
            } else {
                self.rebuild_worktree(checkout, archived, made)?;
            }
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
            let mut kept = self.put_back_kept(
                &record,
                archive.kind,
                checkout,
                &archived.kept,
                made,
                &|made| self.mark(archives, &archive.name, Some(made)),
            )?;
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
        // An archive without host data or files has nothing for the hook to
        // check, so its restore leaves the step and the mark's `host` out.
        let holds_host = archive.host.is_some() || !archive.host_files.is_empty();
        if archives.hook().is_some() && holds_host {
            made.host = true;
            self.mark(archives, &archive.name, Some(made))?;
            let into = archive.path.join(self.host.host_dir());
            if let Err(refusal) =
                host_files::put_back(archives, archive, workspace, &into, self.checkpoint)?
            {
                return Ok(Err(refusal));
            }
        }
        (self.checkpoint)("host")?;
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

    /// Makes the worktree of `checkout` at its archived commit, on its
    /// branch, which the archive left in the repository, or which the run
    /// creates at the pin when it has gone.
    fn rebuild_worktree(
        &self,
        checkout: &mut Checkout,
        archived: &ArchivedCheckout,
        made: &mut MadeSoFar,
    ) -> Result<(), Error> {
        // A restore that stopped partway leaves the repository listing a
        // worktree whose directory the person deleted, and git refuses to
        // check the branch out again until that entry is gone.
        self.backend.prune_checkouts(&checkout.source)?;
        if archived.detached {
            made.branches.push(None);
            let commit = self.backend.add_detached_checkout(
                &checkout.source,
                &checkout.path,
                &archived.commit,
            )?;
            checkout.commit = Some(commit);
            return Ok(());
        }
        let created = if self.branch_to_create(checkout, archived)?.is_none() {
            None
        } else {
            self.backend
                .create_branch(&checkout.source, &checkout.branch, &archived.commit)?
        };
        made.branches.push(created);
        let commit =
            self.backend
                .add_checkout(&checkout.source, &checkout.path, &checkout.branch)?;
        checkout.commit = Some(commit);
        Ok(())
    }

    /// Returns the commit at which the restore of the worktree `checkout`
    /// creates its branch, or `None` when it makes none, because the
    /// worktree is detached or the repository holds the branch already.
    fn branch_to_create(
        &self,
        checkout: &Checkout,
        archived: &ArchivedCheckout,
    ) -> Result<Option<String>, Error> {
        if archived.detached
            || self
                .backend
                .branch_tip(&checkout.source, &checkout.branch)?
                .is_some()
        {
            return Ok(None);
        }
        Ok(Some(archived.commit.clone()))
    }

    /// Puts back what `kept` holds into `checkout`, a checkout of a
    /// workspace of `kind` whose uncommitted work is back already, and
    /// returns what it put back. A clone's references go with the clone, so
    /// a reference that the clone already holds, such as a branch that the
    /// clone started with, takes the kept value. A reference that it makes
    /// in a worktree's shared repository is recorded in `made`, so a failed
    /// restore deletes it. `record` is the archive's record, which a kept
    /// reference that cannot be made is reported against; `read_record`
    /// refuses such a record, so a record that was read never fails so.
    fn put_back_kept(
        &self,
        record: &Path,
        kind: WorkspaceKind,
        checkout: &Checkout,
        kept: &Kept,
        made: &mut MadeSoFar,
        journal: &dyn Fn(&MadeSoFar) -> Result<(), Error>,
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
            let kept_ref =
                KeptRef::of_commit(&self.host, commit).map_err(|reason| Error::CorruptRecord {
                    path: record.to_path_buf(),
                    source: serde::de::Error::custom(reason),
                })?;
            let reference = kept_ref.as_str().to_owned();
            // The mark names the reference before the run creates it, so a
            // death in between leaves nothing unlisted. A reference that the
            // repository holds already stays, as it may belong to another
            // source.
            let journaled = kind == WorkspaceKind::Worktree
                && self
                    .backend
                    .resolve_commit(RefHolder::Repository(&checkout.source), &reference)?
                    .is_none();
            if journaled {
                made.refs.push((checkout.source.clone(), kept_ref.clone()));
                journal(made)?;
            }
            let created = self.backend.create_ref(path, &reference, commit)?;
            if journaled && !created {
                // Another restore made the reference between the check and
                // the creation, so it is not this run's to delete.
                made.refs.pop();
                journal(made)?;
            }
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
