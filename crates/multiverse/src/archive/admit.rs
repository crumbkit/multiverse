//! Deciding whether a workspace can be archived.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::archive::{Archive, ArchiveId, ArchiveState, Archives, UnusableReason};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::overlap::{both, each};
use crate::record::{Workspace, WorkspaceState};
use crate::store::MOST_RECORD_BYTES;
use crate::workspaces::{Mode, Removal, RemovalPlan, Workspaces};

mod checkout;
mod not_restored;
mod plan;
mod reads;
mod refusal;
mod submodules;

pub(crate) use not_restored::{NotRestored, first_few, named, stops_working};
pub use plan::{ArchiveOptions, ArchivePlan, ArchivePlanned, Uncommitted};
use reads::{Read, Reading};
pub use refusal::{ArchiveRefusal, FileStatus, Unkeepable, Unkept, UnkeptKind};
pub(super) use submodules::submodule_items;

/// What the records say about an archive of one name.
enum Subject {
    /// The workspace to archive, and an already-durable `Archived` record for
    /// that exact workspace when resuming deletion after a crash.
    Found(Box<Workspace>, Option<Box<Archive>>),
    /// The answer that needs no look at the workspace.
    Done(ArchivePlanned),
}

/// Returns the refusal of a workspace that `mxv new` did not finish, of
/// either kind, or of the first checkout of `workspace` that an archive
/// cannot start on: one that `mxv add` left unfinished, or a clone whose
/// mirror is gone, unless an already-durable `resuming` archive already holds
/// it and its directory is already deleted.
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
        let mirror = &checkout.mirror;
        if !mirror.is_dir() && !retired {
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
    /// cannot be archived, and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::plan_removal`] and of the
    /// backend's commands.
    pub fn plan_archive(
        &self,
        archives: &Archives,
        name: &WorkspaceName,
        options: ArchiveOptions,
        mode: Mode,
    ) -> Result<ArchivePlanned, Error> {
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
        _mode: Mode,
        id: Option<ArchiveId>,
        refresh: bool,
    ) -> Result<ArchivePlanned, Error> {
        let (workspace, resuming) = match self.subject(archives, name)? {
            Subject::Found(workspace, resuming) => (*workspace, resuming.map(|archive| *archive)),
            Subject::Done(planned) => return Ok(planned),
        };
        if let Some(refused) = check_checkouts(&workspace, resuming.as_ref()) {
            return Ok(refused);
        }
        if let Some(refused) = self.check_heads(&workspace) {
            return Ok(refused);
        }
        let mut warnings = Vec::new();
        let mut not_restored = BTreeMap::new();
        let removal = match self.classify(name)? {
            Ok(removal) => removal,
            Err(refused) => return Ok(refused),
        };
        let declared = removal.manifest.clone();
        let id = id.or_else(|| resuming.as_ref().map(|archive| archive.id.clone()));
        let id = match id {
            Some(id) => id,
            None => ArchiveId::mint()?,
        };
        if let Some(existing) = resuming {
            return Ok(ArchivePlanned::Ready(Box::new(ArchivePlan {
                removal,
                options,
                id: existing.id.clone(),
                checkouts: existing.checkouts.clone(),
                lost: existing.lost.clone(),
                resuming: Some(existing),
                uncommitted: Vec::new(),
                disposable: Vec::new(),
                warnings: Vec::new(),
                not_restored: BTreeMap::new(),
            })));
        }
        let reading = Reading {
            archives,
            removal: &removal,
            resuming: None,
            options,
            id: &id,
            refresh,
        };
        let (disposable, read) = both(
            || {
                let mut disposable = self.disk_usage(&workspace)?.disposable;
                disposable.retain(|found| {
                    let item = format!("{}: {}", found.checkout, found.path);
                    removal.disposable.contains(&item)
                });
                Ok(disposable)
            },
            || {
                each(&removal.checkouts, |_, planned| {
                    match self.read_for_plan(&reading, planned) {
                        Ok(Ok(read)) => Ok(read),
                        Ok(Err(refused)) => Err(Ok(refused)),
                        Err(error) => Err(Err(error)),
                    }
                })
            },
        );
        let disposable = disposable?;
        let read = match read {
            Ok(read) => read,
            Err(stopped) => return stopped,
        };
        let mut unkeepable = Unkeepable::default();
        let mut uncommitted = Vec::new();
        let mut checkouts = Vec::new();
        for Read { archived, standing } in read {
            if let Some(standing) = standing {
                uncommitted.push(standing.uncommitted);
                unkeepable.items.extend(standing.unkeepable.items);
                if let Some(lacks) = standing.not_restored {
                    warnings.extend(lacks.warnings(&archived.folder));
                    not_restored.insert(archived.folder.clone(), lacks);
                }
            }
            checkouts.push(archived);
        }
        if let Some(refused) = refuse_manifest(&workspace)? {
            return Ok(refused);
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
            resuming: None,
            checkouts,
            lost,
            uncommitted,
            disposable,
            warnings,
            not_restored,
        };
        let bytes = plan.predicted_bytes(name)?;
        if bytes > MOST_RECORD_BYTES {
            return Ok(ArchivePlanned::Refused(ArchiveRefusal::RecordTooLarge {
                bytes,
                most: MOST_RECORD_BYTES,
                largest: None,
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

    /// Returns what the record of the workspace `name` and any existing
    /// archive say about archiving `name`.
    fn subject(&self, archives: &Archives, name: &WorkspaceName) -> Result<Subject, Error> {
        let refused = |refusal| Ok(Subject::Done(ArchivePlanned::Refused(refusal)));
        let existing = archives.read(name)?;
        let live = self.store.read(name)?;
        match (existing, live) {
            (None, None) => refused(ArchiveRefusal::NotFound),
            (None, Some(workspace)) => Ok(Subject::Found(Box::new(workspace), None)),
            (Some(archive), None) => {
                if archive.state == ArchiveState::Archived {
                    Ok(Subject::Done(ArchivePlanned::Unchanged(Box::new(archive))))
                } else {
                    // Legacy v1–v3 unfinished archive with no workspace: refuse
                    // with NameTaken so `mxv remove --archived` can delete it.
                    refused(ArchiveRefusal::NameTaken(Box::new(archive)))
                }
            }
            (Some(archive), Some(workspace)) => {
                // Only resume an interrupted archive deletion when `archive` is
                // already durable (`Archived`) for this exact workspace, every
                // checkout directory is already absent on disk (`NotFound`),
                // and any on-disk workspace `mxv.toml` still matches the
                // archived copy. Never resume while any checkout directory (or
                // modified workspace manifest) remains on disk, because a
                // restored workspace whose archive was left behind could hold
                // newer edits.
                let same_id = archive.state == ArchiveState::Archived
                    && workspace.id.is_some()
                    && archive.workspace_id == workspace.id;
                let all_checkouts_gone = !workspace.checkouts.is_empty()
                    && workspace.checkouts.iter().all(|checkout| {
                        matches!(
                            fs::symlink_metadata(&checkout.path),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound
                        )
                    });
                if same_id
                    && all_checkouts_gone
                    && crate::archive::record::manifest::matches_archived(&archive, &workspace)?
                {
                    Ok(Subject::Found(Box::new(workspace), Some(Box::new(archive))))
                } else {
                    refused(ArchiveRefusal::NameTaken(Box::new(archive)))
                }
            }
        }
    }

    /// Classifies the workspace `name` as `mxv remove` does, allowing
    /// everything, so an archive can list every refusal at once. The error
    /// side holds the refusal of a checkout that it cannot read.
    fn classify(&self, name: &WorkspaceName) -> Result<Result<Removal, ArchivePlanned>, Error> {
        Ok(match self.plan_for_archive(name)? {
            RemovalPlan::Ready(removal) => Ok(removal),
            RemovalPlan::NotFound => Err(ArchivePlanned::Refused(ArchiveRefusal::NotFound)),
            RemovalPlan::Unowned { checkout, .. } => Err(unusable(
                folder_of(&checkout),
                UnusableReason::of_unowned(checkout.clone()),
            )),
            other @ (RemovalPlan::Dirty { .. }
            | RemovalPlan::IgnoredFiles { .. }
            | RemovalPlan::Unpushed { .. }
            | RemovalPlan::Stashed { .. }) => Err(unusable(
                name.as_str(),
                UnusableReason::Unexpected(format!("{other:?}")),
            )),
        })
    }
}

/// Returns the refusal when a workspace manifest has another hard link, or an
/// error when it exists as a regular file that mxv cannot read. A restored
/// manifest would be a file of its own, which mxv trusts as the person's.
fn refuse_manifest(workspace: &Workspace) -> Result<Option<ArchivePlanned>, Error> {
    let manifest = workspace.manifest_file();
    if manifest == workspace.path {
        return Ok(None);
    }
    let metadata = match fs::symlink_metadata(&manifest) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: manifest,
                source,
            });
        }
    };
    if crate::disk::links(&metadata) > 1 {
        return Ok(Some(unusable(
            "root",
            UnusableReason::ManifestLinked(manifest),
        )));
    }
    crate::store::open(&manifest).map_err(|source| Error::StateUnreadable {
        path: manifest,
        source,
    })?;
    Ok(None)
}
