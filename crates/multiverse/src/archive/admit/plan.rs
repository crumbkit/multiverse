//! The plan that an archive carries out: what the person allowed, what the
//! archive keeps and loses, and the record that it writes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::archive::admit::{
    ArchiveRefusal, DeclaredPaths, EarlierArchive, NotRestored, TestOutput,
};
use crate::archive::ignored::{self, IgnoredEntry, IgnoredKind, IgnoredSource};
use crate::archive::record::now;
use crate::archive::root::{RootEntry, RootKind, Scanned};
use crate::archive::{
    ARCHIVE_MAX_FILE, Archive, ArchiveId, ArchiveState, ArchivedCheckout, DIGEST_LENGTH,
    NO_HOST_ARCHIVE_VERSION, RECORD_FILE,
};
use crate::disk::DisposablePath;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::workspaces::{CheckoutRemoval, Fate, Removal};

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
    /// What the archive does with browser-test output.
    pub test_output: TestOutput,
    /// What the archive does with each other path that only a repository's
    /// `mxv.toml` declares disposable.
    pub declared: DeclaredPaths,
}

impl Default for ArchiveOptions {
    fn default() -> Self {
        Self::new(false, false)
    }
}

impl ArchiveOptions {
    /// Returns the options with `--force` as given, the largest file
    /// [`ARCHIVE_MAX_FILE`], and what a question of `mxv archive` names: no
    /// browser-test output goes for its name, and each path that only a
    /// repository's `mxv.toml` declares disposable goes.
    #[must_use]
    pub const fn new(force: bool, containers_ran: bool) -> Self {
        Self {
            force,
            containers_ran,
            max_file: ARCHIVE_MAX_FILE,
            test_output: TestOutput::AsDeclared,
            declared: DeclaredPaths::Delete,
        }
    }

    /// Returns the options with the largest file that the archive keeps
    /// set to `bytes`.
    #[must_use]
    pub const fn with_max_file(mut self, bytes: u64) -> Self {
        self.max_file = bytes;
        self
    }

    /// Returns the options with `test_output` for browser-test output.
    #[must_use]
    pub const fn with_test_output(mut self, test_output: TestOutput) -> Self {
        self.test_output = test_output;
        self
    }

    /// Returns the options with `declared` for each other path that only a
    /// repository's `mxv.toml` declares disposable.
    #[must_use]
    pub const fn with_declared(mut self, declared: DeclaredPaths) -> Self {
        self.declared = declared;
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
    /// An earlier run's record, when this run finishes that archive.
    pub resuming: Option<Archive>,
    /// The finished archive of an earlier workspace that holds the name,
    /// which takes a dated name before this archive starts, or `None`.
    pub earlier: Option<EarlierArchive>,
    /// Each checkout as the archive would record it. The commits of the
    /// uncommitted work are written later, so a checkout that the archive
    /// still retires has none yet.
    pub checkouts: Vec<ArchivedCheckout>,
    /// What the archive would lose, with `--force`.
    pub lost: Vec<String>,
    /// The uncommitted work of each checkout that the archive retires and
    /// keeps, in the order of the checkouts.
    pub uncommitted: Vec<Uncommitted>,
    /// Each ignored file or link that the archive keeps, in the order of
    /// the checkouts.
    pub ignored: Vec<IgnoredSource>,
    /// Each disposable directory that the archive deletes, with its size
    /// measured before the checkouts move.
    pub disposable: Vec<DisposablePath>,
    /// The extra entries of the workspace's directory that the archive
    /// copies, without digests.
    pub root: Vec<String>,
    /// Why the list of commits on this machine may be incomplete, such as
    /// an origin that could not be fetched, and what the archive loses
    /// without refusing, such as a clone's hooks.
    pub warnings: Vec<String>,
    /// What a restore would not bring back as it was of each checkout, by
    /// folder, which the warnings name and which the archive compares with the
    /// checkout once it has moved it.
    pub(crate) not_restored: BTreeMap<String, NotRestored>,
    /// The state that the archive's record starts in, which
    /// [`record_start`] took from `resuming`.
    pub(super) start: RecordStart,
}

/// The state that the record of an [`ArchivePlan`] starts in. A record
/// that resumes an earlier run never goes back, and a record that has
/// finished is never resumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::archive) enum RecordStart {
    /// No earlier run retired every checkout.
    Retiring,
    /// The earlier run that this one resumes had already retired every
    /// checkout.
    Retired,
}

impl RecordStart {
    /// Returns the archive state that the record is written in.
    const fn state(self) -> ArchiveState {
        match self {
            Self::Retiring => ArchiveState::Retiring,
            Self::Retired => ArchiveState::Retired,
        }
    }
}

/// Returns the state that the record of an archive starts in when it
/// resumes `earlier`, the record of an earlier run. An earlier record that
/// says [`ArchiveState::Archived`] has finished and holds the name, so it
/// is refused as [`ArchiveRefusal::NameTaken`], as an archived record
/// beside a workspace of its name is.
pub(in crate::archive) fn record_start(
    earlier: Option<&Archive>,
) -> Result<RecordStart, ArchiveRefusal> {
    match earlier {
        None => Ok(RecordStart::Retiring),
        Some(archive) => match archive.state {
            ArchiveState::Retiring => Ok(RecordStart::Retiring),
            ArchiveState::Retired => Ok(RecordStart::Retired),
            ArchiveState::Archived => Err(ArchiveRefusal::NameTaken(Box::new(archive.clone()))),
        },
    }
}

/// The outcome of [`Workspaces::plan_archive`](crate::Workspaces::plan_archive).
#[derive(Debug)]
pub enum ArchivePlanned {
    /// Nothing is in the way.
    Ready(Box<ArchivePlan>),
    /// An earlier run deleted the workspace's record and did not mark the
    /// archive as finished. [`Lifecycle::finish`](crate::Lifecycle::finish)
    /// finishes it.
    Finish(Box<Archive>),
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

    /// Returns each ignored entry that the archive keeps from the checkouts
    /// that still stand, as its archived path and where it lies on the disk,
    /// in the order of the checkouts.
    pub(in crate::archive) fn ignored_sources(&self) -> Vec<(String, PathBuf)> {
        self.removal
            .checkouts
            .iter()
            .filter(|planned| planned.directory == Fate::Removed)
            .flat_map(|planned| {
                ignored::on_disk(
                    &self.ignored_in(&planned.checkout.name),
                    &planned.checkout.path,
                )
            })
            .collect()
    }

    /// Returns each ignored entry that the archive keeps of the checkout
    /// `folder`.
    pub(in crate::archive) fn ignored_in(&self, folder: &str) -> Vec<IgnoredSource> {
        self.ignored
            .iter()
            .filter(|source| source.folder == folder)
            .cloned()
            .collect()
    }

    /// Returns the record of the archive of the workspace `name`, in the
    /// state [`ArchiveState::Retiring`], or [`ArchiveState::Retired`] when
    /// the earlier run that this one resumes had already retired every
    /// checkout, so a resumed archive never goes back.
    pub(in crate::archive) fn record(&self, name: &WorkspaceName) -> Archive {
        let workspace = &self.removal.workspace;
        // An earlier run's item stays only when this run cannot read it
        // again: the checkout that held it is gone. While any checkout
        // stands, the workspace's directory is still whole too, so its items
        // are read again.
        let stands = |planned: &&CheckoutRemoval| planned.directory == Fate::Removed;
        let all_gone = !self
            .removal
            .checkouts
            .iter()
            .any(|planned| stands(&planned));
        let already_lost = |item: &String| {
            all_gone
                || self.removal.checkouts.iter().any(|planned| {
                    !stands(&planned) && item.starts_with(&format!("{}: ", planned.checkout.name))
                })
        };
        let mut lost: Vec<String> = self
            .resuming
            .iter()
            .flat_map(|archive| archive.lost.iter().filter(|item| already_lost(item)))
            .cloned()
            .collect();
        for item in &self.lost {
            if !lost.contains(item) {
                lost.push(item.clone());
            }
        }
        let earlier = self.resuming.as_ref();
        Archive {
            version: NO_HOST_ARCHIVE_VERSION,
            id: self.id.clone(),
            state: self.start.state(),
            time: earlier.map_or_else(now, |archive| archive.time),
            name: name.clone(),
            workspace_id: workspace.id.clone(),
            kind: workspace.kind,
            path: workspace.path.clone(),
            ports: workspace.ports.clone(),
            pinned: workspace.pinned,
            containers_ran: self.options.containers_ran
                || earlier.is_some_and(|archive| archive.containers_ran),
            checkouts: self.checkouts.clone(),
            lost,
            root: earlier
                .map(|archive| archive.root.clone())
                .unwrap_or_default(),
            manifest: earlier.and_then(|archive| archive.manifest.clone()),
            manifest_mode: earlier.and_then(|archive| archive.manifest_mode),
            // The entries of a checkout that an earlier run retired exist
            // only in the tar now; a standing checkout's are read again.
            ignored: earlier
                .map(|archive| {
                    archive
                        .ignored
                        .iter()
                        .filter(|entry| {
                            !self.removal.checkouts.iter().any(|planned| {
                                stands(&planned) && planned.checkout.name == entry.folder()
                            })
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            host: workspace.host.clone(),
            // The files that an earlier run's hook wrote stay listed, so a
            // resumed archive keeps them and does not run the hook again.
            host_files: earlier
                .map(|archive| archive.host_files.clone())
                .unwrap_or_default(),
            restoring: None,
        }
    }

    /// Returns the size that the record of this plan would have, in bytes,
    /// with the digests of the files that `scanned` found, which nothing has
    /// read yet, and the commits of the uncommitted work, which nothing has
    /// written yet, counted at their full length.
    pub(super) fn predicted_bytes(
        &self,
        name: &WorkspaceName,
        scanned: Scanned,
    ) -> Result<u64, Error> {
        let mut archive = self.record(name);
        let mut merged: BTreeMap<String, RootEntry> = archive
            .root
            .drain(..)
            .map(|entry| (entry.path.clone(), entry))
            .collect();
        for mut entry in scanned.entries {
            if let RootKind::File { digest, .. } = &mut entry.kind {
                *digest = "0".repeat(DIGEST_LENGTH);
            }
            merged.insert(entry.path.clone(), entry);
        }
        archive.root = merged.into_values().collect();
        archive.manifest = Some("0".repeat(DIGEST_LENGTH));
        archive.manifest_mode = Some(0o7777);
        archive
            .ignored
            .extend(self.ignored.iter().map(|source| IgnoredEntry {
                path: source.archived(),
                kind: IgnoredKind::File,
                size: source.bytes,
                mode: 0o7777,
                digest: "0".repeat(DIGEST_LENGTH),
            }));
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
