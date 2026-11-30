//! Rebuilding an archived workspace at its archived commits with the git
//! state that the archive kept, and deleting an archive that nobody wants
//! back.

use std::path::{Path, PathBuf};

use crate::archive::host_files;
use crate::archive::ignored::{self, IgnoredRefusal};
use crate::archive::{
    Archive, ArchiveState, ArchivedCheckout, Archives, Kept, KeptRef, RECORD_FILE, RestoreMark,
    RootKind, root,
};
use crate::backend::{Backend, RefHolder, WipCommits};
use crate::error::Error;
use crate::health::{self, Rebuilt};
use crate::host::Host;
use crate::marker::MARKER_FILE;
use crate::name::WorkspaceName;
use crate::record::{Checkout, Workspace, WorkspaceKind};
use crate::runs::Runs;
use crate::store::{self, Created};
use crate::workspaces::{
    CloneStart, Entry, MadeSoFar, Mode, Workspaces, aside, default_branch, delete_directory,
};

/// What a restore may do beyond rebuilding from local state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RestoreOptions {
    /// Whether the restore goes ahead without an ignored entry that is
    /// missing from the tar or differs from its digest, and lists it as
    /// lost.
    pub force: bool,
    /// Whether the restore may open a network connection to each clone's
    /// origin. Without it, a restore reads only local state and refuses
    /// when a clone's mirror is gone. With it, a mirror that is gone is
    /// made again from the origin, and the restore keeps only what the
    /// origin holds.
    pub from_origin: bool,
}

impl RestoreOptions {
    /// Returns the options with `force` and `from_origin` as given.
    #[must_use]
    pub const fn new(force: bool, from_origin: bool) -> Self {
        Self { force, from_origin }
    }
}

/// What a clone's lost mirror took with it, for one checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MirrorLoss {
    /// The checkout's folder.
    pub folder: String,
    /// The mirror that is gone.
    pub mirror: PathBuf,
    /// What only that mirror held, one phrase for each kind, such as
    /// `1 stash`. The commit of `HEAD` is not listed, because the origin may
    /// hold it, but the commits of `HEAD` that origin did not hold when the
    /// workspace was archived are.
    pub items: Vec<String>,
}

/// Something a restore from origin could not put back, because only the
/// lost mirror held it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LostPin {
    /// The checkout's folder.
    pub folder: String,
    /// What was lost, in a phrase.
    pub what: String,
}

/// Why `mxv restore` built nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RestoreRefusal {
    /// A clone's mirror is gone, and the restore may not ask the origin.
    /// `--from-origin` makes the mirror again and restores what the origin
    /// holds.
    MirrorMissing {
        /// Each checkout whose mirror is gone, with what it would lose.
        checkouts: Vec<MirrorLoss>,
    },
    /// No archive has the name.
    NotFound,
    /// The archive has not finished, and `mxv archive` finishes it.
    Unfinished(Box<Archive>),
    /// A workspace holds the name, or something exists at the recorded
    /// path.
    NameTaken {
        /// The workspace's recorded directory.
        path: PathBuf,
        /// Whether a workspace record holds the name.
        record: bool,
    },
    /// A worktree's branch points at another commit than the pin.
    BranchMoved {
        /// The checkout's folder.
        folder: String,
        /// The branch.
        branch: String,
        /// The commit that the archive pinned.
        pinned: String,
        /// The commit that the branch points at now.
        tip: String,
    },
    /// The pinned commit is nowhere that mxv can read it.
    CommitMissing {
        /// The checkout's folder.
        folder: String,
        /// The commit.
        commit: String,
    },
    /// A file of the archive differs from its recorded digest.
    RootFileChanged {
        /// The file, relative to the workspace's directory.
        path: String,
    },
    /// An entry of the archive's tar of ignored files is missing or differs
    /// from its digest; `--force` restores without it.
    IgnoredDamaged {
        /// Each archived path, as `<folder>/<path>`.
        paths: Vec<String>,
    },
    /// The rebuilt workspace already holds something at an ignored entry's
    /// path.
    IgnoredTaken {
        /// Each archived path, as `<folder>/<path>`.
        paths: Vec<String>,
    },
    /// The archive holds files that a host's [`ArchiveHook`](crate::ArchiveHook)
    /// kept, and the [`Archives`] have no hook to check them, so a restore
    /// would drop them. Nothing was written. The host that made the archive
    /// restores it.
    HostHookMissing {
        /// The name of the host profile that owned the workspace, or
        /// `None` when the record names none.
        owner: Option<crate::host::HostName>,
    },
    /// A host file of the archive is missing or differs from its recorded
    /// digest. The restore was undone and the archive is whole.
    HostFilesDamaged {
        /// Each file, relative to the host's directory.
        paths: Vec<String>,
    },
    /// The host's [`ArchiveHook::check`](crate::ArchiveHook::check) refused
    /// the files that the restore put back. The restore was undone and the
    /// archive is whole.
    HostCheckFailed {
        /// The hook's message.
        message: String,
    },
}

/// A restore that [`Workspaces::plan_restore`] found nothing in the way of.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RestorePlan {
    /// The archive.
    pub archive: Archive,
    /// The folder of each clone whose mirror is gone, so the restore, which
    /// the caller asked to fetch, clones the mirror again from the recorded
    /// origin.
    pub missing_mirrors: Vec<String>,
    /// Whether the restore goes ahead without an ignored entry that is
    /// missing from the tar or differs from its digest, and lists it as
    /// lost.
    pub force: bool,
    /// Whether the restore fetches each missing mirror from its origin.
    pub from_origin: bool,
}

/// The outcome of [`Workspaces::plan_restore`].
#[derive(Debug)]
pub enum RestorePlanned {
    /// Nothing is in the way.
    Ready(Box<RestorePlan>),
    /// A workspace record holds the name and no archive needs restoring,
    /// so there is nothing to do. `stale` is the archive that an earlier
    /// restore rebuilt and stopped before it deleted, which has the
    /// workspace's stable id while the workspace's directory and every
    /// checkout's directory are there, as [`Rebuilt::Whole`] says;
    /// [`Workspaces::remove_archive`] deletes it.
    Unchanged {
        /// The archive that an earlier restore left, or `None`.
        stale: Option<Box<Archive>>,
    },
    /// The restore cannot go ahead.
    Refused(RestoreRefusal),
}

/// A host port that a restored workspace could not keep.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PortChange {
    /// The port's name in the manifest.
    pub name: String,
    /// The port that the workspace held.
    pub from: u16,
    /// The port that it holds now.
    pub to: u16,
}

impl PortChange {
    /// Returns the change of the port `name` from `from` to `to`.
    #[must_use]
    pub const fn new(name: String, from: u16, to: u16) -> Self {
        Self { name, from, to }
    }
}

/// The git state besides `HEAD` that a restore put back into one checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PutBack {
    /// The checkout's folder.
    pub folder: String,
    /// The number of files with staged changes.
    pub staged: usize,
    /// The number of files with unstaged changes.
    pub unstaged: usize,
    /// The number of untracked paths.
    pub untracked: usize,
    /// The number of stash entries.
    pub stashes: usize,
    /// Each local branch besides the checkout's own.
    pub branches: Vec<String>,
    /// Each tag that `origin` does not hold.
    pub tags: Vec<String>,
    /// Each per-worktree reference, by its name below `refs/worktree/`.
    pub worktree: Vec<String>,
    /// Each reference below [`KEPT_NAMESPACE`](crate::archive::KEPT_NAMESPACE) that keeps a commit no other
    /// reference reaches.
    pub kept: Vec<String>,
    /// Each submodule that the checkout's index names, which the restore
    /// leaves uninitialised.
    pub submodules: Vec<String>,
    /// Each ignored file or link written back into the checkout from the
    /// archive's tar, as its archived path, such as `app/.env`.
    pub ignored: Vec<String>,
}

impl PutBack {
    /// Reports whether the restore put back nothing besides `HEAD` and
    /// found no submodule.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                folder: self.folder.clone(),
                ..Self::default()
            }
    }
}

/// What [`Workspaces::restore`] rebuilt.
#[derive(Debug)]
#[non_exhaustive]
pub struct Restored {
    /// The workspace's record.
    pub workspace: Workspace,
    /// The ports that changed.
    pub ports: Vec<PortChange>,
    /// What the restore put back into each checkout, in the record's
    /// order.
    pub put_back: Vec<PutBack>,
    /// Each ignored entry, as its archived path, that a forced restore left
    /// out because the tar lacked it or it differed from its digest.
    pub lost: Vec<String>,
    /// Each pin of a lost mirror that origin did not hold, so the restore
    /// could not put it back.
    pub lost_pins: Vec<LostPin>,
    /// What the restore could not finish after it wrote the record, such
    /// as a pin that it could not delete.
    pub warnings: Vec<String>,
}

/// The outcome of [`Workspaces::restore`].
#[derive(Debug)]
pub enum RestoreOutcome {
    /// The workspace is back.
    Restored(Box<Restored>),
    /// Nothing was built, and the archive is whole.
    Refused(RestoreRefusal),
}

/// What [`Workspaces::remove_archive`] did.
#[derive(Debug)]
#[non_exhaustive]
pub struct ArchivedRemoval {
    /// The archive that it deleted.
    pub archive: Archive,
    /// Why a pin could not be deleted, for each one.
    pub warnings: Vec<String>,
    /// The directory of the archived workspace's service data, which
    /// [`crate::Lifecycle::delete_archive`] deleted, or `None` when it had
    /// none or a live workspace has the archive's stable id.
    pub services: Option<std::path::PathBuf>,
}

impl<B: Backend> Workspaces<B> {
    /// Returns whether the archive `name` can be restored, and changes
    /// nothing. With `options.force`, the restore leaves out an ignored
    /// entry whose tar entry is damaged instead of refusing. It reads only
    /// local state: a clone whose mirror is gone refuses with
    /// [`RestoreRefusal::MirrorMissing`] unless `options.from_origin`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] when the archive
    /// holds the mark of a restore that stopped after it made the
    /// workspace's directory, and the directory holds an entry that the
    /// mark does not account for. Returns the errors of [`Archives::read`],
    /// and of the backend's lookups.
    pub fn plan_restore(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: RestoreOptions,
    ) -> Result<RestorePlanned, Error> {
        self.same_host(archives)?;
        let RestoreOptions { force, from_origin } = options;
        let refused = |refusal| Ok(RestorePlanned::Refused(refusal));
        let workspace = self.store.read(name)?;
        let Some(archive) = archives.read(name)? else {
            if workspace.is_some() {
                return Ok(RestorePlanned::Unchanged { stale: None });
            }
            return refused(RestoreRefusal::NotFound);
        };
        if archive.state != ArchiveState::Archived {
            return refused(RestoreRefusal::Unfinished(Box::new(archive)));
        }
        // A workspace of the archive's id whose directories are partly
        // gone refuses below, because the archive may hold the only copies
        // of its files.
        if let Some(workspace) = &workspace
            && health::rebuilt(&archive, workspace) == Rebuilt::Whole
        {
            return Ok(RestorePlanned::Unchanged {
                stale: Some(Box::new(archive)),
            });
        }
        let record = workspace.is_some();
        if record || !path_is_free(&archive)? {
            return refused(RestoreRefusal::NameTaken {
                path: archive.path,
                record,
            });
        }
        if !archive.host_files.is_empty() && archives.hook().is_none() {
            return refused(RestoreRefusal::HostHookMissing {
                owner: archive.owner().cloned(),
            });
        }
        refuse_other_files(&archive, &self.host)?;
        if let Some(path) = root::first_changed(archives, &archive)? {
            return refused(RestoreRefusal::RootFileChanged { path });
        }
        let mut missing_mirrors = Vec::new();
        let mut gone = Vec::new();
        for checkout in &archive.checkouts {
            if let Some(mirror) = &checkout.mirror {
                let exists = mirror.join("HEAD").is_file();
                let lost = !exists || self.pins_gone(checkout)?;
                if lost && checkout.origin.is_none() {
                    return refused(missing_commit(checkout));
                }
                if lost {
                    if from_origin {
                        missing_mirrors.push(checkout.folder.clone());
                    } else {
                        gone.push(MirrorLoss {
                            folder: checkout.folder.clone(),
                            mirror: mirror.clone(),
                            items: lost_items(checkout),
                        });
                    }
                    continue;
                }
                if let Some(refusal) = self.missing(checkout)? {
                    return refused(refusal);
                }
                continue;
            }
            if !checkout.source.is_dir() {
                return Err(Error::RepositoryNotFound {
                    path: checkout.source.clone(),
                });
            }
            if let Some(refusal) = self.missing(checkout)? {
                return refused(refusal);
            }
            if checkout.detached {
                continue;
            }
            let tip = self
                .backend
                .branch_tip(&checkout.source, &checkout.branch)?;
            if let Some(tip) = tip
                && tip != checkout.commit
            {
                return refused(RestoreRefusal::BranchMoved {
                    folder: checkout.folder.clone(),
                    branch: checkout.branch.clone(),
                    pinned: checkout.commit.clone(),
                    tip,
                });
            }
        }
        if !gone.is_empty() {
            return refused(RestoreRefusal::MirrorMissing { checkouts: gone });
        }
        Ok(RestorePlanned::Ready(Box::new(RestorePlan {
            archive,
            missing_mirrors,
            force,
            from_origin,
        })))
    }

    /// Rebuilds the workspace of `confirmed`, which
    /// [`Workspaces::plan_restore`] returned and the caller confirmed, and
    /// deletes the archive. It checks the plan again first. A failure
    /// deletes what the run made and keeps the archive.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of the backend's commands and of the writes.
    pub fn restore(
        &self,
        archives: &Archives,
        confirmed: RestorePlan,
        runs: &Runs,
    ) -> Result<RestoreOutcome, Error> {
        self.same_host(archives)?;
        let name = confirmed.archive.name.clone();
        let options = RestoreOptions::new(confirmed.force, confirmed.from_origin);
        let plan = match self.plan_restore(archives, &name, options)? {
            RestorePlanned::Ready(plan) => *plan,
            RestorePlanned::Refused(refusal) => return Ok(RestoreOutcome::Refused(refusal)),
            // Another command restored the workspace after the plan.
            RestorePlanned::Unchanged { .. } => {
                return Ok(RestoreOutcome::Refused(RestoreRefusal::NameTaken {
                    path: confirmed.archive.path,
                    record: true,
                }));
            }
        };
        let mut original = plan.archive;
        // A restore that died left a mark of what it made. It is undone
        // here, under the lock that the caller holds, before this run makes
        // anything.
        if original.restoring.is_some() {
            self.undo_stopped_restore(archives, &mut original)?;
        }
        let mut archive = original.clone();
        let mut warnings = Vec::new();
        let mut lost_pins = Vec::new();
        let mut fresh = Vec::new();
        if plan.from_origin {
            for (checkout, kept) in archive.checkouts.iter_mut().zip(&original.checkouts) {
                let Some(mirror) = kept.mirror.as_deref() else {
                    continue;
                };
                if self.ensure_mirror(kept, mirror, &mut warnings)? {
                    if let Some(refusal) = self.salvage(checkout, &mut lost_pins)? {
                        return Ok(RestoreOutcome::Refused(refusal));
                    }
                    fresh.push(kept.folder.clone());
                } else if let Some(refusal) = self.missing(kept)? {
                    return Ok(RestoreOutcome::Refused(refusal));
                }
            }
        }
        (self.checkpoint)("mirrors")?;
        // The record is written last, once every checkout is in place, so
        // it is written live.
        let mut workspace = archive.workspace().finished().with_host(&self.host);
        let mut made = MadeSoFar {
            record_not_ours: true,
            ..MadeSoFar::default()
        };
        let mut put_back = Vec::new();
        let mut lost = Vec::new();
        let built = self.rebuild(
            archives,
            &archive,
            plan.force,
            &mut workspace,
            &mut made,
            &mut put_back,
            &mut lost,
            runs,
        );
        let ports = match built {
            Ok(Ok(ports)) => ports,
            Ok(Err(refusal)) => {
                if self.unmake(&archive, &workspace, &made) {
                    self.clear_mark(archives, &archive.name);
                }
                return Ok(RestoreOutcome::Refused(refusal));
            }
            Err(error) => {
                if self.unmake(&archive, &workspace, &made) {
                    self.clear_mark(archives, &archive.name);
                }
                return Err(error);
            }
        };
        // The workspace's record exists now, so the mark must go before
        // anything can remove the workspace and leave the mark to name a
        // directory that something else may hold by then.
        self.mark(archives, &archive.name, None)?;
        (self.checkpoint)("record")?;
        if archive.containers_ran {
            runs.remember_containers(&archive.name)?;
        }
        // A mirror made again holds none of the archive's pins.
        let mut pinned = original;
        pinned
            .checkouts
            .retain(|checkout| !fresh.contains(&checkout.folder));
        warnings.extend(self.delete_pins(&pinned));
        if let Err(error) = archives.delete(&archive) {
            warnings.push(format!(
                "mxv rebuilt the workspace and could not delete its archive; `mxv remove --archived {}` deletes it: {error}",
                archive.name
            ));
        }
        Ok(RestoreOutcome::Restored(Box::new(Restored {
            workspace,
            ports,
            put_back,
            lost,
            lost_pins,
            warnings,
        })))
    }

    /// Deletes what a failed restore made, as `made` records it, and the
    /// root files that it wrote back.
    /// Returns whether every step succeeded.
    fn unmake(&self, archive: &Archive, workspace: &Workspace, made: &MadeSoFar) -> bool {
        if made.directory {
            let _ = root::delete_entries(&archive.root, &archive.path);
        }
        self.undo(workspace, made)
    }

    /// Undoes what a restore of `archive` that died made, as the mark in the
    /// record lists it, and writes the record without the mark. When the
    /// mark says the restore made the workspace's directory, it deletes the
    /// directory with everything in it, but only after it checks that the
    /// mark accounts for every entry there, as [`refuse_other_files`]
    /// says. It deletes an empty directory at the path when the mark was
    /// written before the directory, because the restore may have died
    /// between making it and writing the mark again. Each step tolerates
    /// what is already gone, so the function can run again after it stops
    /// partway.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] before it deletes
    /// anything when the directory holds an entry that the mark does not
    /// account for, and the errors of writing the record.
    pub(crate) fn undo_stopped_restore(
        &self,
        archives: &Archives,
        archive: &mut Archive,
    ) -> Result<(), Error> {
        let Some(RestoreMark(mut made)) = archive.restoring.clone() else {
            return Ok(());
        };
        refuse_other_files(archive, &self.host)?;
        made.record_not_ours = true;
        let workspace = archive.workspace().finished().with_host(&self.host);
        let mut clean = self.unmake(archive, &workspace, &made);
        if made.directory {
            // What the run left beside what the mark lists, such as a
            // half-written temporary file, goes with the directory it made,
            // and the directory is then empty for a second pass.
            delete_directory(&archive.path)?;
            if !clean {
                clean = self.unmake(archive, &workspace, &made);
            }
        } else {
            let _ = std::fs::remove_dir(&archive.path);
        }
        if !clean {
            return Err(Error::Unwritable {
                path: archive.path.clone(),
                source: std::io::Error::other(
                    "mxv could not delete everything that the stopped restore made, so the archive keeps its mark and the next restore or repair tries again",
                ),
            });
        }
        archive.restoring = None;
        archives.write(archive)
    }

    /// Writes the record of `name` without its mark after a failed restore
    /// deleted what the run made. The caller reports the failure that
    /// stopped the run, so a write that fails leaves the mark, which the
    /// next restore or a repair undoes again.
    fn clear_mark(&self, archives: &Archives, name: &WorkspaceName) {
        let _ = self.mark(archives, name, None);
    }

    /// Writes the record of `name` with `made` as its mark, or without a
    /// mark, before the run makes what `made` lists. It changes only the
    /// mark of the record that is on disk, so what a restore from an origin
    /// trims from its own copy of the archive is never written.
    fn mark(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        made: Option<&MadeSoFar>,
    ) -> Result<(), Error> {
        let Some(mut record) = archives.read(name)? else {
            return Ok(());
        };
        record.restoring = made.map(|made| RestoreMark(made.clone()));
        archives.write(&mut record)
    }

    /// Fetches the origin of the clone `checkout` into its mirror, as a
    /// person asked with `--from-origin`, and returns whether the mirror
    /// holds none of the archive's pins, so the caller restores only what
    /// the origin holds. A mirror that is gone is made again, and a failed
    /// fetch deletes the empty mirror that the run made. A mirror that
    /// still holds the archive's pins is fetched when the origin answers,
    /// because its branches are what the clone starts with, and the pin
    /// keeps the commit when it does not.
    fn ensure_mirror(
        &self,
        checkout: &ArchivedCheckout,
        mirror: &Path,
        warnings: &mut Vec<String>,
    ) -> Result<bool, Error> {
        let _lock = self.lock_mirror(mirror)?;
        let exists = mirror.join("HEAD").is_file();
        let fresh = !exists || self.pins_gone(checkout)?;
        let Some(origin) = &checkout.origin else {
            return Ok(false);
        };
        self.backend.prepare_mirror(mirror)?;
        let fetched = self
            .backend
            .fetch_mirror(mirror, origin, &default_branch(&checkout.base));
        match fetched {
            Ok(()) => {}
            Err(error) if !fresh => warnings.push(format!(
                "mxv could not fetch the origin of {}, so the restored clone starts from what its mirror last fetched: {error}",
                checkout.folder
            )),
            Err(error) => {
                if !exists {
                    delete_directory(mirror)?;
                }
                return Err(error);
            }
        }
        Ok(fresh)
    }

    /// Reports whether the mirror of `checkout` no longer holds the pin of
    /// its `HEAD`, so every pin that the archive kept there is gone.
    fn pins_gone(&self, checkout: &ArchivedCheckout) -> Result<bool, Error> {
        Ok(self
            .backend
            .resolve_commit(checkout.pin_holder(), &checkout.pin)?
            .is_none())
    }

    /// Changes `checkout`, whose mirror was made again from the origin, to
    /// what that mirror holds: it starts at the archived commit when the
    /// origin holds it, else at the tip of the archived branch on the
    /// origin, else at the origin's default branch, and it keeps only the
    /// pins whose objects the mirror holds. It adds each thing it leaves
    /// out to `lost`, and returns the refusal when the origin holds no
    /// branch to start from.
    fn salvage(
        &self,
        checkout: &mut ArchivedCheckout,
        lost: &mut Vec<LostPin>,
    ) -> Result<Option<RestoreRefusal>, Error> {
        let Some(mirror) = checkout.mirror.clone() else {
            return Ok(None);
        };
        let holder = RefHolder::Mirror(&mirror);
        let holds = |object: &str| -> Result<bool, Error> {
            Ok(self.backend.resolve_commit(holder, object)?.is_some())
        };
        let folder = checkout.folder.clone();
        let mut lose = |what: String| {
            lost.push(LostPin {
                folder: folder.clone(),
                what,
            });
        };
        if !holds(&checkout.commit)? {
            let archived = checkout.commit.clone();
            let default = default_branch(&checkout.base);
            let mut start = None;
            for branch in [checkout.branch.as_str(), default.as_str()] {
                if let Some(tip) = self
                    .backend
                    .resolve_commit(holder, &format!("refs/heads/{branch}"))?
                {
                    start = Some((branch.to_owned(), tip));
                    break;
                }
            }
            let Some((branch, tip)) = start else {
                return Ok(Some(missing_commit(checkout)));
            };
            lose(format!(
                "the archived commit {archived}, so the checkout starts at {tip}, the tip of {branch} on origin"
            ));
            checkout.commit = tip;
            checkout.upstream = None;
        }
        // The destructuring has no `..`, so a field added to `Kept` fails to
        // compile here until this decides what to keep of it.
        let Kept {
            wip,
            stashes,
            branches,
            tags,
            worktree,
            orphans,
        } = std::mem::take(&mut checkout.kept);
        let mut now = Kept::default();
        if let Some(wip) = wip {
            if holds(&wip.index)? && holds(&wip.worktree)? {
                now.wip = Some(wip);
            } else {
                lose("the uncommitted work".to_owned());
            }
        }
        for stash in stashes {
            if holds(&stash.commit)? {
                now.stashes.push(stash);
            } else {
                lose(format!("the stash {}", stash.message));
            }
        }
        let named = [
            ("the local branch", branches, &mut now.branches),
            ("the tag", tags, &mut now.tags),
            ("the per-worktree reference", worktree, &mut now.worktree),
        ];
        for (label, names, keep) in named {
            for (name, object) in names {
                if holds(&object)? {
                    keep.insert(name, object);
                } else {
                    lose(format!("{label} {name}"));
                }
            }
        }
        for commit in orphans {
            if holds(&commit)? {
                now.orphans.push(commit);
            } else {
                lose(format!("the commit {commit}, which no branch reaches"));
            }
        }
        checkout.kept = now;
        Ok(None)
    }

    /// Returns the refusal of `checkout` when the repository that holds its
    /// pins lacks its commit or a commit that the archive kept.
    fn missing(&self, checkout: &ArchivedCheckout) -> Result<Option<RestoreRefusal>, Error> {
        let mut commits = vec![checkout.commit.clone()];
        commits.extend(checkout.kept.commits());
        for commit in commits {
            if self
                .backend
                .resolve_commit(checkout.pin_holder(), &commit)?
                .is_none()
            {
                return Ok(Some(RestoreRefusal::CommitMissing {
                    folder: checkout.folder.clone(),
                    commit,
                }));
            }
        }
        Ok(None)
    }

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
    fn rebuild(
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
            .clone()
            .unwrap_or_else(|| archived.pin_repository().display().to_string());
        let start = if archived.detached {
            CloneStart::Detached(&archived.commit)
        } else {
            CloneStart::Pinned(&archived.commit)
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

    /// Deletes every pin of `archive`, those that its record names and any
    /// other below each checkout's pin directory, and returns why one could
    /// not be deleted, for each one.
    fn delete_pins(&self, archive: &Archive) -> Vec<String> {
        let mut warnings = Vec::new();
        for checkout in &archive.checkouts {
            let repository = checkout.pin_repository();
            if !repository.is_dir() {
                continue;
            }
            let holder = checkout.pin_holder();
            let dir = checkout.pin_dir();
            let mut pins: Vec<String> = checkout.pins().into_iter().map(|(pin, _)| pin).collect();
            match self.backend.refs_under(holder, dir) {
                Ok(found) => {
                    for (rest, _) in found {
                        let pin = format!("{dir}{rest}");
                        if !pins.contains(&pin) {
                            pins.push(pin);
                        }
                    }
                }
                Err(error) => warnings.push(format!(
                    "mxv could not list the pins below {dir} in {}: {error}",
                    repository.display()
                )),
            }
            for pin in pins {
                if let Err(error) = self.backend.delete_ref(holder, &pin) {
                    warnings.push(format!(
                        "mxv could not delete the pin {pin} in {}: {error}",
                        repository.display()
                    ));
                }
            }
        }
        warnings
    }

    /// Deletes the archive `name` and its pins, and returns what it deleted,
    /// or `None` when no archive has the name. The caller reports an archive
    /// that has not finished.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns [`Error::Unwritable`] when the archive cannot be deleted.
    pub fn remove_archive(
        &self,
        archives: &Archives,
        archive: Archive,
        mode: Mode,
    ) -> Result<ArchivedRemoval, Error> {
        self.same_host(archives)?;
        if mode == Mode::DryRun {
            return Ok(ArchivedRemoval {
                archive,
                warnings: Vec::new(),
                services: None,
            });
        }
        let warnings = self.delete_pins(&archive);
        (self.checkpoint)("unpinned")?;
        archives.delete(&archive)?;
        Ok(ArchivedRemoval {
            archive,
            warnings,
            services: None,
        })
    }

    /// Abandons `archive`, an archive that stopped before it deleted any
    /// checkout: it deletes the archive's pins, its private tar and its
    /// record with [`Workspaces::remove_archive`], and then moves the
    /// workspace record back to live with [`Store::abandon`](crate::Store::abandon).
    /// The record goes before the state moves, so a run that stops between
    /// them leaves a retiring workspace with no archive record, which
    /// [`Workspaces::repair`] moves to live. It returns `None` and changes
    /// nothing unless `archive` is [`ArchiveState::Retiring`], the
    /// workspace of its name is the one it archives, and that workspace is
    /// untouched (`health::untouched`). A workspace record without a state,
    /// as an older mxv wrote it, reads as live, so its state does not move.
    /// In [`Mode::DryRun`] it deletes nothing. The caller holds the
    /// workspace's lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of reading the workspace record, of
    /// [`Workspaces::remove_archive`] and of [`Store::abandon`](crate::Store::abandon).
    pub fn abandon_archive(
        &self,
        archives: &Archives,
        archive: Archive,
        mode: Mode,
    ) -> Result<Option<ArchivedRemoval>, Error> {
        self.same_host(archives)?;
        let Some(mut workspace) = self.store.read(&archive.name)? else {
            return Ok(None);
        };
        if archive.state != ArchiveState::Retiring
            || !health::same_workspace(&archive, &workspace)
            || !health::untouched(&workspace, &self.host)
        {
            return Ok(None);
        }
        let removal = self.remove_archive(archives, archive, mode)?;
        if mode == Mode::DryRun {
            return Ok(Some(removal));
        }
        (self.checkpoint)("unrecorded")?;
        if workspace.state().archive().is_some() {
            self.store.abandon(&mut workspace)?;
        }
        (self.checkpoint)("abandoned")?;
        Ok(Some(removal))
    }
}

/// Reports whether the path of `archive` is free for a restore: nothing is
/// there, or the archive's mark covers what is there. The mark covers a
/// directory that it says the restore made, and an empty directory when the
/// mark was written before the restore made one. Any other occupant is the
/// person's, so it is never deleted.
fn path_is_free(archive: &Archive) -> Result<bool, Error> {
    match (Entry::at(&archive.path)?, &archive.restoring) {
        (Entry::Absent, _) => Ok(true),
        (Entry::Present, Some(mark)) if mark.made_directory() => Ok(true),
        (Entry::Present, Some(_)) => {
            Ok(store::read_dir(&archive.path).is_ok_and(|mut entries| entries.next().is_none()))
        }
        _ => Ok(false),
    }
}

/// Refuses with [`Error::StoppedRestoreHoldsOtherFiles`] when the mark of
/// `archive` says that its stopped restore made the workspace's directory
/// and the directory holds an entry that the mark does not account for. A
/// directory that the restore made holds only what the run wrote, so any
/// other entry is the person's, and deleting the directory would lose it.
///
/// # Errors
///
/// Returns the refusal, and [`Error::StateUnreadable`] when a directory
/// cannot be read.
pub(crate) fn refuse_other_files(archive: &Archive, host: &Host) -> Result<(), Error> {
    let Some(RestoreMark(made)) = &archive.restoring else {
        return Ok(());
    };
    if !made.directory {
        return Ok(());
    }
    let paths = other_files(archive, made, host)?;
    if paths.is_empty() {
        return Ok(());
    }
    Err(Error::StoppedRestoreHoldsOtherFiles {
        name: archive.name.clone(),
        path: archive.path.clone(),
        paths,
    })
}

/// What the mark of a stopped restore accounts for in the workspace's
/// directory.
struct Accounted {
    /// Each checkout that the run started, and the name that an undo that
    /// stopped partway moved it aside to. Everything inside belongs to the
    /// run.
    whole: Vec<PathBuf>,
    /// Each file or link that the run wrote at the root: `AGENTS.md`, the
    /// manifest, the marker and the archive's root files.
    files: Vec<PathBuf>,
    /// Each directory among the archive's root entries, whose own entries
    /// are checked against the archive's list.
    dirs: Vec<PathBuf>,
}

/// Returns each entry of the directory of `archive` that `made` does not
/// account for, relative to the directory and sorted. The mark accounts
/// for each checkout that the run started, `AGENTS.md`, the archive's root
/// entries and the manifest once the run marked them as written, the
/// marker once it did, and the temporary file `.<name>.<pid>.<n>.tmp` or
/// `.<name>.<pid>.tmp` that a write of one of those files leaves when it
/// stops.
fn other_files(archive: &Archive, made: &MadeSoFar, host: &Host) -> Result<Vec<String>, Error> {
    let workspace = archive.workspace().with_host(host);
    let started = made.clones.max(made.branches.len());
    let mut accounted = Accounted {
        whole: Vec::new(),
        files: Vec::new(),
        dirs: Vec::new(),
    };
    for checkout in workspace.checkouts.iter().take(started) {
        accounted.whole.push(checkout.path.clone());
        accounted.whole.extend(aside(&checkout.path, host));
    }
    // The run marks `AGENTS.md`, the manifest and the root files as written
    // in one step, before it writes any of them.
    if made.agents {
        accounted.files.push(workspace.agents_file());
        for entry in &archive.root {
            let path = archive.path.join(&entry.path);
            match entry.kind {
                RootKind::Directory { .. } => accounted.dirs.push(path),
                RootKind::File { .. } | RootKind::Link { .. } => accounted.files.push(path),
            }
        }
    }
    if made.manifest {
        accounted.files.push(workspace.manifest_file());
    }
    if made.marker {
        accounted.files.push(archive.path.join(MARKER_FILE));
    }
    if made.host {
        accounted.whole.push(archive.path.join(host.host_dir()));
    }
    let mut found = Vec::new();
    find_other_files(&archive.path, "", &accounted, &mut found)?;
    found.sort();
    Ok(found)
}

/// Adds each entry of `dir` that `accounted` does not account for to
/// `found`, as `prefix` followed by its name, and looks inside each
/// directory of the archive's root entries.
fn find_other_files(
    dir: &Path,
    prefix: &str,
    accounted: &Accounted,
    found: &mut Vec<String>,
) -> Result<(), Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    };
    let entries = match store::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(unreadable(source)),
    };
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let shown = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if accounted.files.contains(&path) {
            continue;
        }
        // A checkout and a root directory entry are directories that the
        // run made. Anything else at their path, such as a regular file or
        // a link, is the person's.
        let directory = || std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir());
        if accounted.whole.contains(&path) {
            if !directory() {
                found.push(shown);
            }
            continue;
        }
        if accounted.dirs.contains(&path) {
            if directory() {
                find_other_files(&path, &shown, accounted, found)?;
            } else {
                found.push(shown);
            }
            continue;
        }
        let half_written =
            store::temp_of(&name).any(|target| accounted.files.contains(&dir.join(target)));
        if !half_written {
            found.push(shown);
        }
    }
    Ok(())
}

/// Returns the checkout's folder of the archived path `path`, such as `app`
/// of `app/.env`.
fn folder_of(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

/// Returns the refusal of a checkout whose commit is gone.
fn missing_commit(checkout: &ArchivedCheckout) -> RestoreRefusal {
    RestoreRefusal::CommitMissing {
        folder: checkout.folder.clone(),
        commit: checkout.commit.clone(),
    }
}

/// Returns one phrase for each kind of thing that `kept` holds, such as
/// `1 stash`, for a refusal that lists what a lost mirror took with it.
fn lost_items(checkout: &ArchivedCheckout) -> Vec<String> {
    let kept = &checkout.kept;
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let mut items = Vec::new();
    if !checkout.local_only.is_empty() {
        let of = if checkout.detached {
            "its detached HEAD".to_owned()
        } else {
            checkout.branch.clone()
        };
        items.push(format!(
            "{} of {of} that origin did not hold when archived",
            plural(checkout.local_only.len(), "commit", "commits")
        ));
    }
    if kept.wip.is_some() {
        items.push("uncommitted work".to_owned());
    }
    if !kept.stashes.is_empty() {
        items.push(plural(kept.stashes.len(), "stash", "stashes"));
    }
    for name in kept.branches.keys() {
        items.push(format!("the local branch {name}"));
    }
    for name in kept.tags.keys() {
        items.push(format!("the tag {name}"));
    }
    if !kept.worktree.is_empty() {
        items.push(plural(
            kept.worktree.len(),
            "per-worktree reference",
            "per-worktree references",
        ));
    }
    if !kept.orphans.is_empty() {
        items.push(format!(
            "{} that no branch reaches",
            plural(kept.orphans.len(), "commit", "commits")
        ));
    }
    items
}
