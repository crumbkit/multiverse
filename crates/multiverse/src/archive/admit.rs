//! Deciding whether a workspace can be archived.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::archive::root::{self, Scanned};
use crate::archive::{Archive, ArchiveId, Archives, UnusableReason};
use crate::backend::Backend;
use crate::error::Error;
use crate::health::{ArchiveCase, archive_case, pins_gone};
use crate::name::WorkspaceName;
use crate::record::{Made, Workspace, WorkspaceKind, WorkspaceState};
use crate::store::MOST_RECORD_BYTES;
use crate::workspaces::{Allow, Fate, Mode, Removal, RemovalPlan, Workspaces};

mod checkout;
mod earlier;
mod ignored_files;
mod largest;
mod not_restored;
mod plan;
mod refusal;
mod settle;
mod submodules;

pub use earlier::EarlierArchive;
use earlier::{Beside, half_moved};
pub(crate) use not_restored::NotRestored;
#[cfg(test)]
pub(super) use plan::RecordStart;
pub(super) use plan::record_start;
pub use plan::{ArchiveOptions, ArchivePlan, ArchivePlanned, Uncommitted};
pub use refusal::{ArchiveRefusal, FileStatus, Unkeepable, Unkept, UnkeptKind};
pub use settle::{DeclaredPaths, TestOutput};
pub(super) use submodules::submodule_items;

/// What the records say about an archive of one name.
enum Subject {
    /// The workspace to archive, and the archive that has its name.
    Found(Box<Workspace>, Beside),
    /// The answer that needs no look at the workspace.
    Done(ArchivePlanned),
}

/// Returns the refusal of a workspace that `mxv new` did not finish, of
/// either kind, or of the first checkout of `workspace` that an archive
/// cannot start on: one that `mxv add` left unfinished, or a clone whose
/// mirror is gone, unless an earlier run of this archive `resuming` already
/// retired the clone.
fn check_checkouts(workspace: &Workspace, resuming: Option<&Archive>) -> Option<ArchivePlanned> {
    if workspace.state() == WorkspaceState::Creating {
        return Some(ArchivePlanned::Refused(ArchiveRefusal::Creating));
    }
    for checkout in &workspace.checkouts {
        if workspace.is_unfinished(checkout) {
            return Some(unusable(&checkout.name, UnusableReason::AddUnfinished));
        }
        let retired = resuming.is_some_and(|archive| {
            archive
                .checkouts
                .iter()
                .any(|kept| kept.folder == checkout.name)
        }) && !checkout.path.exists();
        if let Made::Clone { mirror } = &checkout.made
            && !mirror.is_dir()
            && !retired
        {
            return Some(ArchivePlanned::Refused(ArchiveRefusal::MirrorMissing {
                folder: checkout.name.clone(),
                mirror: mirror.clone(),
            }));
        }
    }
    None
}

/// Returns the refusal of a checkout in `folder` that an archive cannot
/// read, for `reason`.
fn unusable(folder: &str, reason: UnusableReason) -> ArchivePlanned {
    ArchivePlanned::Refused(ArchiveRefusal::Unusable {
        folder: folder.to_owned(),
        reason,
    })
}

/// Returns the last component of `path`, which names a checkout's folder.
fn folder_of(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

impl<B: Backend> Workspaces<B> {
    /// Returns what archiving the workspace `name` would do, or why it
    /// cannot be archived, and changes nothing but the remote branches that
    /// a clone holds. In [`Mode::Change`] it first puts back a checkout that
    /// an earlier run left moved aside, so the classification reads it in
    /// its place.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of [`Workspaces::plan_removal`] and of the
    /// backend's commands.
    pub fn plan_archive(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: ArchiveOptions,
        mode: Mode,
    ) -> Result<ArchivePlanned, Error> {
        self.same_host(archives)?;
        self.admit(archives, name, options, mode, None, true)
    }

    /// Classifies the workspace `name` for an archive. `id` is the id of
    /// the archive when the caller already chose it. `refresh` says whether
    /// to list what a restore would not bring back as it was, as warnings.
    /// Nothing is fetched either way.
    pub(super) fn admit(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: ArchiveOptions,
        mode: Mode,
        id: Option<ArchiveId>,
        refresh: bool,
    ) -> Result<ArchivePlanned, Error> {
        let (workspace, resuming, earlier) = match self.subject(archives, name)? {
            Subject::Found(workspace, beside) => {
                let (resuming, earlier) = beside.parts();
                (*workspace, resuming, earlier)
            }
            Subject::Done(planned) => return Ok(planned),
        };
        self.check_owner(&workspace)?;
        let start = match record_start(resuming.as_ref()) {
            Ok(start) => start,
            Err(refusal) => return Ok(ArchivePlanned::Refused(refusal)),
        };
        if mode == Mode::Change {
            self.put_back(&workspace)?;
        }
        if let Some(refused) = check_checkouts(&workspace, resuming.as_ref()) {
            return Ok(refused);
        }
        if let Some(refused) = self.check_heads(&workspace) {
            return Ok(refused);
        }
        let mut warnings = Vec::new();
        let mut not_restored = BTreeMap::new();
        let mut removal = match self.classify(name)? {
            Ok(removal) => removal,
            Err(refused) => return Ok(refused),
        };
        // A refusal offers an archive with `--force`, which deletes each of
        // these whatever this archive does with them.
        let declared = removal.manifest.clone();
        settle::settle(&mut removal, options);
        // The removal plans the disposable directories again once the checkouts
        // are gone and finds none, so the result takes what this plan measures.
        let disposable = self.measured(&workspace, &removal)?;
        // The archive record's id comes first, because the pins that an
        // earlier run made carry it, and then the id that the workspace's
        // state names, which a run that stopped before it wrote the record
        // left.
        let id = id
            .or_else(|| resuming.as_ref().map(|archive| archive.id.clone()))
            .or_else(|| workspace.state().archive().cloned());
        let id = match id {
            Some(id) => id,
            None => ArchiveId::mint()?,
        };
        let mut unkeepable = Unkeepable::default();
        let mut uncommitted = Vec::new();
        let mut ignored = Vec::new();
        let mut checkouts = Vec::new();
        for planned in &removal.checkouts {
            let folder = planned.checkout.name.as_str();
            let path = &planned.checkout.path;
            let earlier = resuming
                .as_ref()
                .and_then(|archive| archive.checkouts.iter().find(|kept| kept.folder == folder));
            if planned.directory != Fate::Removed {
                match earlier {
                    Some(kept) => checkouts.push(kept.clone()),
                    None => {
                        return Ok(unusable(folder, UnusableReason::DirectoryGone));
                    }
                }
                continue;
            }
            if planned.partial_worktree() {
                return Ok(unusable(folder, UnusableReason::RemovalStopped));
            }
            let head = self.backend.head(path)?;
            let Some(commit) = head.commit.clone() else {
                let reason = self.why_no_commit(&planned.checkout, &head);
                return Ok(unusable(folder, reason));
            };
            let concealed = self.backend.concealed(path, &self.host)?;
            if workspace.kind == WorkspaceKind::Worktree
                && let Some(submodule) = concealed.submodules.first()
            {
                let reason = UnusableReason::Submodule(submodule.path.clone());
                return Ok(unusable(folder, reason));
            }
            uncommitted.push(self.scan_checkout(
                &removal,
                planned,
                &concealed,
                options.max_file,
                &mut unkeepable,
                &mut ignored,
            )?);
            if refresh {
                let left_out = uncommitted.last().map(|work| work.left_out.as_slice());
                let lacks = self.not_restored(archives, planned, path, left_out.unwrap_or(&[]))?;
                warnings.extend(lacks.warnings(folder));
                not_restored.insert(folder.to_owned(), lacks);
            }
            let local_only = self.backend.local_only_commits(path, "HEAD", &self.host)?;
            let kept = self.kept(workspace.kind, planned, head.branch.as_deref())?;
            checkouts.push(self.archived(planned, head, commit, local_only, kept, &id)?);
        }
        let generated = self.written_agents(&workspace)?;
        let scanned = root::scan(
            &workspace,
            &generated,
            root::Owner::of(archives, &self.host),
        )?;
        if let Some(refused) = refuse_root(&workspace, &scanned) {
            return Ok(refused);
        }
        for special in &scanned.special {
            unkeepable.push(
                "root",
                &workspace.path,
                UnkeptKind::Root {
                    entry: special.name.clone(),
                },
            );
        }
        if !options.force && !unkeepable.is_empty() {
            unkeepable.manifest = declared;
            return Ok(ArchivePlanned::Refused(ArchiveRefusal::Unkeepable(
                Box::new(unkeepable),
            )));
        }
        let lost = if options.force {
            let mut lost: Vec<String> = unkeepable.items.iter().map(Unkept::to_string).collect();
            lost.extend(removal.manifest.iter().cloned());
            lost
        } else {
            Vec::new()
        };
        let plan = ArchivePlan {
            removal,
            options,
            id,
            resuming,
            earlier,
            checkouts,
            lost,
            uncommitted,
            ignored,
            disposable,
            root: scanned.paths(),
            warnings,
            not_restored,
            start,
        };
        let largest = largest::largest(&plan, &scanned);
        let bytes = plan.predicted_bytes(name, scanned)?;
        if bytes > MOST_RECORD_BYTES {
            return Ok(ArchivePlanned::Refused(ArchiveRefusal::RecordTooLarge {
                bytes,
                most: MOST_RECORD_BYTES,
                largest,
            }));
        }
        Ok(ArchivePlanned::Ready(Box::new(plan)))
    }

    /// Returns the refusal of a checkout of `workspace` whose `HEAD` names
    /// no commit, which the classification could not read.
    fn check_heads(&self, workspace: &Workspace) -> Option<ArchivePlanned> {
        workspace
            .checkouts
            .iter()
            .filter(|checkout| checkout.path.is_dir())
            .find_map(|checkout| {
                let head = self.backend.head(&checkout.path).ok()?;
                (head.commit.is_none())
                    .then(|| unusable(&checkout.name, self.why_no_commit(checkout, &head)))
            })
    }

    /// Returns what the record of the workspace `name` and its archive say
    /// about an archive of it. The case of the two records comes from
    /// `health::archive_case`, which `mxv list` and `mxv repair` read too.
    fn subject(&self, archives: &Archives, name: &WorkspaceName) -> Result<Subject, Error> {
        let refused = |refusal| Ok(Subject::Done(ArchivePlanned::Refused(refusal)));
        let existing = archives.read(name)?;
        let live = self.store.read(name)?;
        let Some(archive) = existing else {
            return match live {
                None => refused(ArchiveRefusal::NotFound),
                Some(workspace) => Ok(Subject::Found(Box::new(workspace), Beside::Nothing)),
            };
        };
        let all = archives.list()?;
        let reading = archive_case(&archive, live.as_ref(), &all.archives, |archive| {
            pins_gone(&self.backend, archive)
        })?;
        let boxed = || Box::new(archive.clone());
        if let Some(refusal) = half_moved(&archive, live.as_ref(), &reading) {
            return refused(refusal);
        }
        match reading.case {
            ArchiveCase::Finishable => Ok(Subject::Done(ArchivePlanned::Finish(boxed()))),
            ArchiveCase::WorkspaceRemoved => refused(ArchiveRefusal::WorkspaceRemoved(boxed())),
            ArchiveCase::PinsGone => refused(ArchiveRefusal::PinsGone(boxed())),
            ArchiveCase::Renaming(old, dated) => {
                let other = if old.name == archive.name { dated } else { old };
                refused(ArchiveRefusal::RenameUnfinished(Box::new(other.clone())))
            }
            ArchiveCase::Resumable(workspace) => {
                let beside = Beside::Resumed(boxed());
                Ok(Subject::Found(Box::new(workspace.clone()), beside))
            }
            ArchiveCase::ArchivedBesideWorkspace(workspace) => {
                match self.earlier(archives, &archive, workspace, reading.rename)? {
                    Some(earlier) => Ok(Subject::Found(
                        Box::new(workspace.clone()),
                        Beside::Earlier(Box::new(earlier)),
                    )),
                    None => refused(ArchiveRefusal::NameTaken(boxed())),
                }
            }
            ArchiveCase::BesideNewerWorkspace | ArchiveCase::RestoreUnfinished => {
                refused(ArchiveRefusal::NameTaken(boxed()))
            }
            ArchiveCase::Archived | ArchiveCase::RestoreStopped => {
                Ok(Subject::Done(ArchivePlanned::Unchanged(boxed())))
            }
        }
    }

    /// Classifies the workspace `name` as `mxv remove` does, allowing
    /// everything, so an archive can list every refusal at once. The error
    /// side holds the refusal of a checkout that it cannot read.
    fn classify(&self, name: &WorkspaceName) -> Result<Result<Removal, ArchivePlanned>, Error> {
        let allow = Allow {
            discard_changes: true,
            delete_unmerged: true,
        };
        Ok(match self.plan_removal(name, allow)? {
            RemovalPlan::Ready(removal) => Ok(removal),
            RemovalPlan::NotFound => Err(ArchivePlanned::Refused(ArchiveRefusal::NotFound)),
            RemovalPlan::Locked {
                checkout, reason, ..
            } => Err(unusable(
                folder_of(&checkout),
                UnusableReason::Locked(reason),
            )),
            RemovalPlan::Unowned { checkout, .. } => Err(unusable(
                folder_of(&checkout),
                UnusableReason::of_unowned(checkout.clone()),
            )),
            other @ (RemovalPlan::Dirty { .. }
            | RemovalPlan::IgnoredFiles { .. }
            | RemovalPlan::StrayCommits { .. }
            | RemovalPlan::Unpushed { .. }
            | RemovalPlan::Stashed { .. }) => Err(unusable(
                name.as_str(),
                UnusableReason::Unexpected(format!("{other:?}")),
            )),
        })
    }
}

/// Returns the refusal of a directory of `workspace` that an archive could
/// not finish on: an entry that `scanned` could not read or empty, or a
/// workspace manifest that has another hard link. A restored manifest would
/// be a file of its own, which mxv trusts as the person's.
fn refuse_root(workspace: &Workspace, scanned: &Scanned) -> Option<ArchivePlanned> {
    if !scanned.blocked.is_empty() {
        return Some(unusable(
            "root",
            UnusableReason::Blocked(scanned.blocked.clone()),
        ));
    }
    let manifest = workspace.manifest_file();
    let hard_linked = fs::symlink_metadata(&manifest)
        .is_ok_and(|metadata| metadata.is_file() && crate::disk::links(&metadata) > 1);
    hard_linked.then(|| unusable("root", UnusableReason::ManifestLinked(manifest.clone())))
}
