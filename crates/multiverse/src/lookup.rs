//! Which manifest a workspace reads.
//!
//! A workspace may hold a manifest of its own at `<workspace>/mxv.toml`,
//! beside its `AGENTS.md` and above its checkouts, which `mxv new` writes
//! from `--manifest` or from a template.
//!
//! A workspace with one checkout reads exactly one manifest, from the
//! first of these that exists:
//!
//! 1. the workspace manifest, [`Workspace::manifest_file`];
//! 2. the `mxv.toml` at the root of the checkout;
//! 3. none, and the workspace is bare.
//!
//! The two files are never merged. Paths in either, such as a process's
//! `cwd` or a `disposable` glob, are relative to the checkout.
//!
//! A workspace with several checkouts reads a merged manifest, as
//! `crates/mxv/docs/decisions/multi-repository-manifests.md` describes:
//! the workspace manifest with its names as written and its paths relative
//! to the workspace's directory, and each checkout's own `mxv.toml` with
//! each process, container, port, volume and postgres service renamed
//! `<prefix>-<name>`, where the prefix is [`checkout_prefix`] of the
//! checkout's folder. Two equal names fail with
//! [`ManifestProblem::NameClash`], and a postgres service whose merged name
//! leaves its group role no room fails with
//! [`ManifestProblem::PostgresNameTooLong`]. The merged manifest's
//! [`FormerDatabases`] name the databases that its postgres services had
//! under their bare names. Each process of the merged
//! manifest has an absolute `cwd`, so it runs in its own checkout.
//!
//! The workspace manifest is trusted as the person's own, because only
//! the person writes `<workspace>/`: mxv copies the file there, and a
//! sandbox that runs agents in the checkout must not let them write the
//! workspace's directory. Its `disposable` globs then count like the
//! config file's, which [`Workspace::manifest_trusted`] decides. A file
//! that is a symbolic link, or a hard link of another file, could be the
//! repository's, so it is read but not trusted. A record whose checkout
//! holds the workspace manifest's path has none, as
//! [`Workspace::checkout_holds_manifest_file`] reports.
//! [`ManifestInputs`] names the files, for a tool that reads them as
//! separate inputs even when the workspace manifest wins.
//!
//! [`ManifestProblem::NameClash`]: crate::manifest::ManifestProblem::NameClash
//! [`ManifestProblem::PostgresNameTooLong`]: crate::manifest::ManifestProblem::PostgresNameTooLong
//! [`FormerDatabases`]: crate::manifest::FormerDatabases

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest::{Joined, Manifest, ManifestError};
use crate::needs::Holder;
use crate::record::{Checkout, Workspace};

mod inputs;
mod joined;
mod mysql;
mod other_units;
mod own_file;
mod secrets;
mod task_home;
#[cfg(test)]
mod tests;

pub use inputs::{ManifestInputs, ManifestSource};
use own_file::OwnFile;
pub use task_home::TaskHome;

/// Returns the prefix of the names that the `mxv.toml` of the checkout
/// whose folder is `folder` declares, in a workspace with several
/// checkouts: the folder name in lower case, with each character other
/// than an ASCII letter, a digit, `-` or `_` written as `-`. The folder
/// `Web.App` has the prefix `web-app`.
#[must_use]
pub fn checkout_prefix(folder: &str) -> String {
    folder
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Returns the name that `name`, declared by the manifest of a checkout
/// with the prefix `prefix`, has in a merged manifest.
#[must_use]
pub fn prefixed(prefix: &str, name: &str) -> String {
    format!("{prefix}-{name}")
}

/// Returns the holder of the needs of `checkout`'s own `mxv.toml`: the
/// checkout's folder in the workspace.
fn holder_of(checkout: &Checkout) -> Holder {
    Holder::Checkout(checkout.path.file_name().map_or_else(
        || checkout.name.clone(),
        |folder| folder.to_string_lossy().into_owned(),
    ))
}

impl Workspace {
    /// Returns the path of the workspace manifest, `<workspace>/mxv.toml`,
    /// whether or not it exists.
    #[must_use]
    pub fn manifest_file(&self) -> PathBuf {
        self.path.join(&*self.names.file)
    }

    /// Reports whether the workspace has more than one checkout, so it
    /// reads a merged manifest whose checkouts' names carry a prefix.
    #[must_use]
    pub fn has_several_checkouts(&self) -> bool {
        self.checkouts.len() > 1
    }

    /// Returns the checkout whose `mxv.toml` a workspace with one checkout
    /// reads, and that the paths of either manifest are relative to: the
    /// first checkout.
    #[must_use]
    pub fn manifest_checkout(&self) -> Option<&Checkout> {
        self.checkouts.first()
    }

    /// Returns the directory that the paths of the workspace manifest are
    /// relative to: the workspace's directory for a workspace with several
    /// checkouts, or else the checkout, or else the workspace's directory.
    #[must_use]
    pub fn manifest_root(&self) -> &Path {
        if self.has_several_checkouts() {
            return &self.path;
        }
        self.manifest_checkout()
            .map_or(self.path.as_path(), |checkout| checkout.path.as_path())
    }

    /// Reports whether the workspace manifest is the person's own: it
    /// exists, no checkout holds its path, and it is a regular file with
    /// no other hard link, so no repository can have written it. Only a
    /// trusted workspace manifest's `disposable` globs are deleted without
    /// asking.
    #[must_use]
    pub fn manifest_trusted(&self) -> bool {
        if self.checkout_holds_manifest_file() {
            return false;
        }
        fs::symlink_metadata(self.manifest_file()).is_ok_and(|metadata| {
            metadata.file_type().is_file() && crate::disk::links(&metadata) == 1
        })
    }

    /// Returns the manifest that the workspace reads, as the module docs
    /// describe, or `None` when the workspace is bare.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file, which never falls back to
    /// another one, and for a workspace with several checkouts, a
    /// [`ManifestProblem::NameClash`] or a name that is too long.
    ///
    /// [`ManifestProblem::NameClash`]: crate::manifest::ManifestProblem::NameClash
    pub fn manifest(&self) -> Result<Option<Manifest>, ManifestError> {
        self.manifest_for(None)
    }

    /// Returns the manifest that `checkout` reads as [`Workspace::manifest`]
    /// does, or that [`Workspace::manifest_checkout`] reads when `checkout`
    /// is `None`, with its paths checked against that checkout. In a
    /// workspace with several checkouts, it returns the checkout's own
    /// `mxv.toml`, with its names and paths as written, for a `checkout`,
    /// and the merged manifest for `None`.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of the chosen file.
    pub fn manifest_for(
        &self,
        checkout: Option<&Checkout>,
    ) -> Result<Option<Manifest>, ManifestError> {
        if self.has_several_checkouts() {
            return match checkout {
                Some(checkout) => Manifest::read_as(&checkout.path, &self.names),
                None => self.merged_manifest(),
            };
        }
        let checkout = checkout.or_else(|| self.manifest_checkout());
        let inputs = self.manifest_inputs_for(checkout);
        let Some(path) = inputs.chosen() else {
            return Ok(None);
        };
        let root = checkout.map_or(self.path.as_path(), |checkout| checkout.path.as_path());
        let manifest = Manifest::read_file_as(path, root, &Joined::default(), &self.names)?;
        // The checkout's own file holds its needs under the checkout's
        // folder, and the workspace manifest's stay under the workspace.
        let manifest = match (manifest, checkout) {
            (Some(manifest), Some(checkout)) if inputs.workspace.as_deref() != Some(path) => Some(
                mysql::own(manifest.held_by(holder_of(checkout)), &checkout.name, path)?,
            ),
            (manifest, _) => manifest
                .map(|manifest| mysql::named(manifest, path))
                .transpose()?,
        };
        // A linked workspace manifest may be a repository's, so it marks
        // no provider deployed.
        let manifest = match manifest {
            Some(mut manifest)
                if inputs.workspace.as_deref() == Some(path) && !self.manifest_trusted() =>
            {
                crate::manifest::deployed::drop_untrusted(&mut manifest, path);
                Some(manifest)
            }
            manifest => manifest,
        };
        let manifest = manifest
            .map(|mut manifest| {
                let others = other_units::Others {
                    checkouts: &BTreeMap::new(),
                    deployed: manifest.deployed.keys().cloned().collect(),
                };
                other_units::check(&manifest, path, &others)?;
                other_units::resolve(&mut manifest, &others);
                Ok(manifest)
            })
            .transpose()?;
        self.finish(manifest)
    }

    /// Returns `manifest`, the whole manifest that the workspace runs, once
    /// no deployed table of it names the folder of one of the workspace's
    /// checkouts, with a warning for each consumer key of a table that names
    /// no process and for each route that no unit can serve.
    ///
    /// # Errors
    ///
    /// Returns the error of [`crate::manifest::deployed::check_folders`].
    fn finish(&self, mut manifest: Option<Manifest>) -> Result<Option<Manifest>, ManifestError> {
        if let Some(manifest) = &mut manifest {
            let checkouts: Vec<(String, std::path::PathBuf)> = self
                .checkouts
                .iter()
                .filter_map(|checkout| {
                    checkout.path.file_name().map(|folder| {
                        (folder.to_string_lossy().into_owned(), checkout.path.clone())
                    })
                })
                .collect();
            let folders: Vec<String> = checkouts.iter().map(|(folder, _)| folder.clone()).collect();
            crate::manifest::deployed::check_folders(manifest, &folders)?;
            crate::manifest::deployed::warn_unknown_consumers(manifest, &checkouts);
            manifest.warn_unserved_routes();
        }
        Ok(manifest)
    }

    /// Returns the workspace manifest alone, with its paths checked
    /// against [`Workspace::manifest_root`] and, for a workspace with
    /// several checkouts, against the names that the checkouts' own
    /// `mxv.toml` files declare, or `None` when it does not exist or a
    /// checkout holds it.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of the workspace manifest, or, for a
    /// workspace with several checkouts, of the first checkout manifest
    /// that cannot be read, whose `path` is that checkout's file.
    pub fn workspace_manifest(&self) -> Result<Option<Manifest>, ManifestError> {
        let Some(path) = self.workspace_manifest_input() else {
            return Ok(None);
        };
        let mut joined = Joined::default();
        if self.has_several_checkouts() {
            // A checkout's file that does not parse fails this read with
            // its own error, as it fails the merged manifest, so both reads
            // check the workspace manifest against the same names.
            for read in self.own_files() {
                let own = read?;
                joined.add_merged(&own.manifest, &|name| own.merged(name));
            }
            self.join_checkouts(&mut joined);
        }
        Manifest::read_file_as(&path, self.manifest_root(), &joined, &self.names)
    }

    /// Returns each checkout's own `mxv.toml` that exists, in the record's
    /// order, or the error of a file that cannot be read or whose prefixed
    /// postgres or mysql service is too long.
    fn own_files(&self) -> Vec<Result<OwnFile<'_>, ManifestError>> {
        self.checkouts
            .iter()
            .filter_map(
                |checkout| match Manifest::read_as(&checkout.path, &self.names) {
                    Ok(Some(own)) => {
                        let prefix = checkout_prefix(&checkout.name);
                        let path = checkout.path.join(&*self.names.file);
                        let renamed = own.services_renamed(&|name| prefixed(&prefix, name));
                        let checked = own_file::check_postgres_names(checkout, &path, &renamed)
                            .and_then(|()| mysql::renamed(renamed, &checkout.name, &prefix, &path));
                        Some(checked.map(|manifest| OwnFile {
                            checkout,
                            path,
                            prefix,
                            manifest,
                        }))
                    }
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                },
            )
            .collect()
    }

    /// Adds the folder of each of the workspace's checkouts to `joined`.
    fn join_checkouts(&self, joined: &mut Joined) {
        for checkout in &self.checkouts {
            if let Some(folder) = checkout.path.file_name() {
                joined.add_checkout(&folder.to_string_lossy());
            }
        }
    }
}
