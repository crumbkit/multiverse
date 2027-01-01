//! The plan that an archive carries out: what the person allowed, what the
//! archive keeps and loses, and the record that it writes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::archive::admit::NotRestored;
use crate::archive::record::now;
use crate::archive::{
    ARCHIVE_MAX_FILE, ARCHIVE_VERSION, Archive, ArchiveId, ArchiveRefusal, ArchiveState,
    ArchivedCheckout, DIGEST_LENGTH, RECORD_FILE,
};
use crate::disk::DisposablePath;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::workspaces::Removal;

/// What the person lets `mxv archive` do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ArchiveOptions {
    /// Lose what the archive cannot keep, and list it in the record.
    pub force: bool,
    /// Whether any of the workspace's containers has run.
    pub containers_ran: bool,
    /// The largest file of a checkout's uncommitted work that the archive
    /// keeps, in bytes. A larger file cannot be kept.
    pub max_file: u64,
}

impl Default for ArchiveOptions {
    fn default() -> Self {
        Self::new(false, false)
    }
}

impl ArchiveOptions {
    /// Returns the options with `--force` as given and the largest file
    /// [`ARCHIVE_MAX_FILE`].
    #[must_use]
    pub const fn new(force: bool, containers_ran: bool) -> Self {
        Self {
            force,
            containers_ran,
            max_file: ARCHIVE_MAX_FILE,
        }
    }

    /// Returns the options with the largest file that the archive keeps
    /// set to `bytes`.
    #[must_use]
    pub const fn with_max_file(mut self, bytes: u64) -> Self {
        self.max_file = bytes;
        self
    }
}

/// The uncommitted work of one checkout, which an archive keeps as the
/// commits `wip-index` and `wip`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Uncommitted {
    /// The checkout's folder.
    pub folder: String,
    /// Each change and untracked path, as `git status --porcelain` prints
    /// it, such as `?? notes.md`.
    pub changes: Vec<String>,
    /// Each file, relative to the checkout, that is over
    /// [`ArchiveOptions::max_file`], whose uncommitted content the commits
    /// leave out. Only an archive with `force` gets this far with one.
    pub left_out: Vec<String>,
}

/// An archive that [`Workspaces::plan_archive`](crate::Workspaces::plan_archive) found nothing in the way of.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ArchivePlan {
    /// The classification of the workspace by [`Workspaces::plan_removal`](crate::Workspaces::plan_removal).
    pub removal: Removal,
    /// What the person allowed.
    pub options: ArchiveOptions,
    /// The id of the archive, which names its pins.
    pub id: ArchiveId,
    /// An already-durable `Archived` record for this exact workspace when
    /// resuming a crash that occurred during workspace deletion after
    /// `archive.json` was written.
    pub resuming: Option<Archive>,
    /// Each checkout as the archive would record it. The commits of the
    /// uncommitted work are written later, so a checkout that the archive
    /// still retires has none yet.
    pub checkouts: Vec<ArchivedCheckout>,
    /// What the archive would lose, with `--force`.
    pub lost: Vec<String>,
    /// The uncommitted work of each checkout that the archive retires and
    /// keeps, in the order of the checkouts.
    pub uncommitted: Vec<Uncommitted>,
    /// Each disposable directory that the archive deletes, with its size
    /// measured before the checkouts are removed.
    pub disposable: Vec<DisposablePath>,
    /// Why the list of commits on this machine may be incomplete, such as
    /// an origin that could not be fetched, and what the archive loses
    /// without refusing, such as a clone's hooks.
    pub warnings: Vec<String>,
    /// What a restore would not bring back as it was of each checkout, by
    /// folder, which the warnings name.
    pub(crate) not_restored: BTreeMap<String, NotRestored>,
}

/// The outcome of [`Workspaces::plan_archive`](crate::Workspaces::plan_archive).
#[derive(Debug)]
pub enum ArchivePlanned {
    /// Nothing is in the way.
    Ready(Box<ArchivePlan>),
    /// No workspace has the name and its archive has finished, so there
    /// is nothing to do.
    Unchanged(Box<Archive>),
    /// The archive cannot go ahead.
    Refused(ArchiveRefusal),
}

impl ArchivePlan {
    /// Returns the files of the checkout `folder` whose uncommitted content
    /// the archive leaves out, because each is over the largest file it
    /// keeps.
    pub(in crate::archive) fn left_out(&self, folder: &str) -> &[String] {
        self.uncommitted
            .iter()
            .find(|work| work.folder == folder)
            .map_or(&[], |work| work.left_out.as_slice())
    }

    /// Returns the `Archived` record of the workspace `name`.
    pub(in crate::archive) fn record(&self, name: &WorkspaceName) -> Archive {
        if let Some(existing) = &self.resuming {
            return existing.clone();
        }
        let workspace = &self.removal.workspace;
        Archive {
            version: ARCHIVE_VERSION,
            id: self.id.clone(),
            state: ArchiveState::Archived,
            time: now(),
            name: name.clone(),
            workspace_id: workspace.id.clone(),
            path: workspace.path.clone(),
            ports: workspace.ports.clone(),
            pinned: workspace.pinned,
            containers_ran: self.options.containers_ran,
            checkouts: self.checkouts.clone(),
            lost: self.lost.clone(),
            manifest: None,
            manifest_mode: None,
        }
    }

    /// Returns the size that the record of this plan would have, in bytes,
    /// with the commits of the uncommitted work counted at their full length.
    pub(super) fn predicted_bytes(&self, name: &WorkspaceName) -> Result<u64, Error> {
        let mut archive = self.record(name);
        archive.manifest = Some("0".repeat(DIGEST_LENGTH));
        archive.manifest_mode = Some(0o0777);
        for checkout in &mut archive.checkouts {
            if checkout.kept.wip.is_none() {
                checkout.kept.wip = Some(crate::archive::KeptWip {
                    index: "0".repeat(DIGEST_LENGTH),
                    worktree: "0".repeat(DIGEST_LENGTH),
                });
            }
        }
        let bytes = serde_json::to_vec_pretty(&archive).map_err(|source| Error::CorruptRecord {
            path: PathBuf::from(RECORD_FILE),
            source,
        })?;
        Ok(bytes.len() as u64 + 1)
    }
}
