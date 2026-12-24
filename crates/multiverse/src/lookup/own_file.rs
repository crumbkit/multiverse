//! A checkout's own `mxv.toml` in a workspace with several checkouts,
//! between its read and its place in the merged manifest.

use std::path::{Path, PathBuf};

use super::prefixed;
use crate::manifest::{Manifest, ManifestError, ManifestProblem};
use crate::record::Checkout;
use crate::service::ServiceKind;
use crate::service::native::postgres::most_service_bytes;

/// The `mxv.toml` of one checkout. Its postgres and mysql services have
/// their merged names. Its units, ports and volumes have the names that
/// the file gives them, because a merged name may be too long to run, which
/// the merge reports after the checks that come before it.
pub(super) struct OwnFile<'a> {
    /// The checkout.
    pub(super) checkout: &'a Checkout,
    /// The file.
    pub(super) path: PathBuf,
    /// The prefix that its names take in the merged manifest.
    pub(super) prefix: String,
    /// What the file declares.
    pub(super) manifest: Manifest,
}

impl OwnFile<'_> {
    /// Returns the merged name of the unit, port or volume `name`.
    pub(super) fn merged(&self, name: &str) -> String {
        prefixed(&self.prefix, name)
    }

    /// Returns the manifest with the merged name of each unit, port and
    /// volume.
    ///
    /// # Errors
    ///
    /// Returns [`ManifestProblem::Unrunnable`] for a merged name that phase
    /// cannot run although it is short enough, such as `_web-api` of a
    /// checkout whose folder is `_web`.
    pub(super) fn units_merged(&self) -> Result<Manifest, ManifestError> {
        self.manifest
            .units_renamed(&|name| self.merged(name))
            .map_err(|unrunnable| ManifestError {
                path: self.path.clone(),
                line: None,
                problem: ManifestProblem::Unrunnable {
                    message: unrunnable.message,
                },
            })
    }
}

/// Checks that no postgres service of `manifest`, the file `path` of
/// `checkout` with its services' merged names, has a name longer than
/// [`most_service_bytes`], so its group role would pass PostgreSQL's
/// limit.
pub(super) fn check_postgres_names(
    checkout: &Checkout,
    path: &Path,
    manifest: &Manifest,
) -> Result<(), ManifestError> {
    let long = manifest.services.iter().find(|(name, service)| {
        service.kind == ServiceKind::Postgres && name.len() > most_service_bytes()
    });
    match long {
        Some((service, _)) => Err(ManifestError {
            path: path.to_path_buf(),
            line: None,
            problem: ManifestProblem::PostgresNameTooLong {
                checkout: checkout.name.clone(),
                service: service.clone(),
            },
        }),
        None => Ok(()),
    }
}
