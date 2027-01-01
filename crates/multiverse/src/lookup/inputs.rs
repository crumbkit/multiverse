//! The files that a workspace's manifest can come from, and which of them the
//! workspace reads.

use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest::MANIFEST_FILE;
use crate::record::{Checkout, Workspace};

/// Which file a workspace's manifest comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestSource {
    /// The workspace manifest at `<workspace>/mxv.toml`.
    Workspace,
    /// The `mxv.toml` at the root of the workspace's checkout.
    Repository,
    /// The workspace has several checkouts, and merges the workspace
    /// manifest and each checkout's `mxv.toml`.
    Merged,
    /// Neither file exists, so the workspace is bare.
    None,
}

/// The manifest files of a workspace that exist, as separate inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestInputs {
    /// The workspace manifest, when it exists.
    pub workspace: Option<PathBuf>,
    /// The checkout's `mxv.toml`, when it exists, for a workspace with one
    /// checkout or for the checkout that the inputs were asked for.
    pub repository: Option<PathBuf>,
    /// For a workspace with several checkouts, the `mxv.toml` of each
    /// checkout that has one, in the record's order. It is empty for a
    /// workspace with one checkout.
    pub checkouts: Vec<PathBuf>,
    /// Whether the workspace has several checkouts, so it merges its files.
    pub merged: bool,
}

impl ManifestInputs {
    /// Returns which file the workspace reads: for a workspace with one
    /// checkout, the workspace manifest when it exists, or else the
    /// checkout's `mxv.toml`, or else none; for a workspace with several
    /// checkouts, the merge of every file, or none when no file exists.
    #[must_use]
    pub fn source(&self) -> ManifestSource {
        if self.merged {
            if self.workspace.is_some() || !self.checkouts.is_empty() {
                ManifestSource::Merged
            } else {
                ManifestSource::None
            }
        } else if self.workspace.is_some() {
            ManifestSource::Workspace
        } else if self.repository.is_some() {
            ManifestSource::Repository
        } else {
            ManifestSource::None
        }
    }

    /// Returns the path of the first file that the workspace reads, or
    /// `None` when it reads none. For a merged manifest, it is the
    /// workspace manifest when it exists, or else the first checkout's
    /// file, and [`ManifestInputs::files`] names every file.
    #[must_use]
    pub fn chosen(&self) -> Option<&Path> {
        if self.merged {
            return self
                .workspace
                .as_deref()
                .or_else(|| self.checkouts.first().map(PathBuf::as_path));
        }
        self.workspace.as_deref().or(self.repository.as_deref())
    }

    /// Returns every file that the workspace reads: the one file of a
    /// workspace with one checkout, or every file of a merged manifest.
    #[must_use]
    pub fn files(&self) -> Vec<&Path> {
        if self.merged {
            self.workspace
                .as_deref()
                .into_iter()
                .chain(self.checkouts.iter().map(PathBuf::as_path))
                .collect()
        } else {
            self.chosen().into_iter().collect()
        }
    }
}

/// Reports whether something is at `path`, without following a symbolic
/// link, so a link that leads nowhere still counts and fails when it is
/// read, instead of letting the next file take its place.
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

impl Workspace {
    /// Returns the workspace manifest's path when it exists and no
    /// checkout holds it.
    pub(super) fn workspace_manifest_input(&self) -> Option<PathBuf> {
        Some(self.manifest_file())
            .filter(|path| exists(path) && !self.checkout_holds_manifest_file())
    }

    /// Returns the workspace's manifest files that exist, for `checkout`,
    /// or for [`Workspace::manifest_checkout`] when `checkout` is `None`.
    /// For a workspace with several checkouts, it also names each
    /// checkout's file in [`ManifestInputs::checkouts`].
    #[must_use]
    pub fn manifest_inputs_for(&self, checkout: Option<&Checkout>) -> ManifestInputs {
        let workspace = self.workspace_manifest_input();
        let repository = checkout
            .or_else(|| self.manifest_checkout())
            .map(|checkout| checkout.path.join(MANIFEST_FILE))
            .filter(|path| exists(path));
        let merged = self.has_several_checkouts();
        let checkouts = if merged {
            self.checkouts
                .iter()
                .map(|checkout| checkout.path.join(MANIFEST_FILE))
                .filter(|path| exists(path))
                .collect()
        } else {
            Vec::new()
        };
        ManifestInputs {
            workspace,
            repository,
            checkouts,
            merged,
        }
    }

    /// Returns the workspace's manifest files that exist, as separate
    /// inputs.
    #[must_use]
    pub fn manifest_inputs(&self) -> ManifestInputs {
        self.manifest_inputs_for(None)
    }
}
