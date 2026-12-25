//! Deletes the disposable paths of a workspace that a caller confirmed,
//! after it checks each one again.

use std::fs;
use std::path::{Path, PathBuf};

use super::{DiskUsage, DisposablePath, KeptPath, absolute, freeable, keep_reason, tree};
use crate::backend::Backend;
use crate::error::Error;
use crate::record::{Checkout, Workspace};
use crate::workspaces::Workspaces;

/// A planned path that [`Workspaces::clean`] could not delete in full.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FailedPath {
    /// The checkout's name, such as `app`.
    pub checkout: String,
    /// The planned path relative to the checkout, such as `target/`.
    pub path: String,
    /// The first file or directory below it that could not be deleted.
    pub failed: PathBuf,
    /// Why it could not be deleted.
    pub error: String,
    /// The bytes that the deletion freed before and after the failure.
    pub bytes: u64,
}

/// What [`Workspaces::clean`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Cleaned {
    /// Why the workspace was busy when the check ran, in which case
    /// nothing was deleted.
    pub busy: Option<String>,
    /// Each planned path that was deleted, with the bytes that deleting it
    /// freed.
    pub deleted: Vec<DisposablePath>,
    /// Each planned path that was kept, with the reason.
    pub kept: Vec<KeptPath>,
    /// Each planned path whose deletion failed partway.
    pub failed: Vec<FailedPath>,
    /// The warnings of the fresh measurement that the run made first.
    pub warnings: Vec<String>,
}

impl<B: Backend> Workspaces<B> {
    /// Deletes the paths of `planned`, which [`Workspaces::disk_usage`]
    /// returned and the caller confirmed, from the checkouts of
    /// `workspace`, and returns what it deleted, kept and failed to delete.
    /// The caller holds the workspace's lock, so no `mxv up` starts it
    /// meanwhile.
    ///
    /// It measures the workspace again first and passes the measurement to
    /// `check`, which returns why the workspace is busy, such as a process
    /// that runs or a file that changed since the plan. A busy workspace
    /// keeps every path. Otherwise it deletes a planned path only while git
    /// still reports it as an ignored path that the disposable set matches,
    /// it holds no `.git` entry, it is not a symbolic link, its parent
    /// directory resolves to a directory inside the checkout, and the
    /// repository tracks no file at or below it. A planned path that fails
    /// a check is kept with the reason. It deletes nothing else: no tracked
    /// file, no git data, and no ignored path outside the disposable set.
    ///
    /// A path whose deletion fails partway is reported with the first entry
    /// that could not be deleted, and the run goes on with the next path.
    /// The bytes freed are measured before and after each deletion.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::disk_usage`], the error of
    /// `check`, and the failure of the git command that lists tracked
    /// files.
    pub fn clean<E: From<Error>>(
        &self,
        workspace: &Workspace,
        planned: &[DisposablePath],
        check: impl FnOnce(&DiskUsage) -> Result<Option<String>, E>,
    ) -> Result<Cleaned, E> {
        let fresh = self.disk_usage(workspace)?;
        let mut cleaned = Cleaned {
            warnings: fresh.warnings.clone(),
            ..Cleaned::default()
        };
        if let Some(reason) = check(&fresh)? {
            cleaned.busy = Some(reason);
            return Ok(cleaned);
        }
        let planned_here = |checkout: &str, path: &str| {
            planned
                .iter()
                .any(|plan| plan.checkout == checkout && plan.path == path)
        };
        for found in fresh.kept {
            if planned_here(&found.checkout, &found.path) {
                cleaned.kept.push(found);
            }
        }
        for plan in planned {
            let still = fresh
                .disposable
                .iter()
                .any(|found| found.checkout == plan.checkout && found.path == plan.path);
            if !still
                && !cleaned
                    .kept
                    .iter()
                    .any(|kept| kept.path == plan.path && kept.checkout == plan.checkout)
            {
                cleaned.kept.push(KeptPath {
                    checkout: plan.checkout.clone(),
                    path: plan.path.clone(),
                    reason: "git no longer reports it as an ignored disposable path".to_owned(),
                });
            }
        }
        for found in fresh.disposable {
            if !planned_here(&found.checkout, &found.path) {
                continue;
            }
            let Some(checkout) = workspace
                .checkouts
                .iter()
                .find(|checkout| checkout.name == found.checkout)
            else {
                continue;
            };
            if let Some(reason) = self.undeletable(checkout, &found.path)? {
                cleaned.kept.push(KeptPath {
                    checkout: found.checkout,
                    path: found.path,
                    reason,
                });
                continue;
            }
            let path = absolute(&checkout.path, &found.path);
            let before = freeable(&path);
            let removed = tree::remove(&checkout.path, &found.path, &mut |_| {});
            let after = if path.exists() { freeable(&path) } else { 0 };
            let bytes = before.saturating_sub(after);
            match removed {
                Ok(()) => cleaned.deleted.push(DisposablePath { bytes, ..found }),
                Err((failed, error)) => cleaned.failed.push(FailedPath {
                    checkout: found.checkout,
                    path: found.path,
                    failed,
                    error: error.to_string(),
                    bytes,
                }),
            }
        }
        Ok(cleaned)
    }

    /// Returns why the disposable `path` of `checkout` fails the checks of
    /// [`Workspaces::clean`] that come after git's report, or `None` when
    /// it passes them.
    pub(crate) fn undeletable(
        &self,
        checkout: &Checkout,
        path: &str,
    ) -> Result<Option<String>, Error> {
        let target = absolute(&checkout.path, path);
        let Ok(metadata) = fs::symlink_metadata(&target) else {
            return Ok(Some("it is gone".to_owned()));
        };
        if metadata.is_symlink() {
            return Ok(Some("it is a symbolic link".to_owned()));
        }
        if metadata.is_dir() != path.ends_with('/') {
            return Ok(Some("its kind changed since the plan".to_owned()));
        }
        let (Ok(root), Some(Ok(parent))) = (
            checkout.path.canonicalize(),
            target.parent().map(Path::canonicalize),
        ) else {
            return Ok(Some("mxv cannot resolve its parent directory".to_owned()));
        };
        if !parent.starts_with(&root) {
            return Ok(Some(
                "its parent directory lies outside the checkout".to_owned(),
            ));
        }
        if let Some(reason) = keep_reason(&checkout.path, path) {
            return Ok(Some(reason));
        }
        if self.backend.tracks(&checkout.path, path)? {
            return Ok(Some("the repository tracks a file in it".to_owned()));
        }
        Ok(None)
    }
}
