//! Reads a manifest from its file, and checks the directories that it
//! names on disk.

use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

use super::{Joined, MOST_MANIFEST_BYTES, Manifest, ManifestCopy, ManifestError, ManifestProblem};
use crate::host::ManifestNames;
use crate::name::{quoted, quoted_path};
use crate::store;

impl Manifest {
    /// Returns the manifest at `<checkout>/mxv.toml`, or `None` when the
    /// checkout has none.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] when the file cannot be read, is larger
    /// than [`MOST_MANIFEST_BYTES`], or breaks the schema.
    pub fn read(checkout: &Path) -> Result<Option<Self>, ManifestError> {
        Self::read_as(checkout, &ManifestNames::MXV)
    }

    /// Returns the manifest at `<checkout>/<file>`, where `names` holds
    /// the host's file name, read under the host's `names` as
    /// [`Manifest::read`] reads mxv's.
    pub(crate) fn read_as(
        checkout: &Path,
        names: &ManifestNames,
    ) -> Result<Option<Self>, ManifestError> {
        Self::read_file_as(
            &checkout.join(&*names.file),
            checkout,
            &Joined::default(),
            names,
        )
    }

    /// Returns the manifest at `path`, whose paths are relative to
    /// `checkout`, or `None` when no file is at `path`. It reads the
    /// workspace manifest above a checkout as [`Manifest::read`] reads the
    /// checkout's own.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] when the file cannot be read, is larger
    /// than [`MOST_MANIFEST_BYTES`], or breaks the schema.
    pub fn read_file(path: &Path, checkout: &Path) -> Result<Option<Self>, ManifestError> {
        Self::read_file_joining(path, checkout, &Joined::default())
    }

    /// Returns the manifest at `path` as [`Manifest::read_file`] does,
    /// parsed as [`Manifest::parse_joining`] parses it with `joined`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Manifest::read_file`].
    pub fn read_file_joining(
        path: &Path,
        checkout: &Path,
        joined: &Joined,
    ) -> Result<Option<Self>, ManifestError> {
        Self::read_file_as(path, checkout, joined, &ManifestNames::MXV)
    }

    /// Returns the manifest at `path` as [`Manifest::read_file_joining`]
    /// does, under the host's `names`.
    pub(crate) fn read_file_as(
        path: &Path,
        checkout: &Path,
        joined: &Joined,
        names: &ManifestNames,
    ) -> Result<Option<Self>, ManifestError> {
        let Some(copy) = Self::read_unparsed(path)? else {
            return Ok(None);
        };
        Self::parse_at_as(copy.text(), path, checkout, joined, names).map(Some)
    }

    /// Parses the manifest `text` as [`Manifest::parse_joining`] does, as
    /// though it were read from `path`, and checks each process's `cwd`
    /// against `checkout` as [`Manifest::read_file`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Manifest::read_file`].
    pub fn parse_at(
        text: &str,
        path: &Path,
        checkout: &Path,
        joined: &Joined,
    ) -> Result<Self, ManifestError> {
        Self::parse_at_as(text, path, checkout, joined, &ManifestNames::MXV)
    }

    /// Parses the manifest `text` as [`Manifest::parse_at`] does, under
    /// the host's `names`.
    pub(crate) fn parse_at_as(
        text: &str,
        path: &Path,
        checkout: &Path,
        joined: &Joined,
        names: &ManifestNames,
    ) -> Result<Self, ManifestError> {
        let manifest = Self::parse_in(text, path, joined, Some(checkout), names)?;
        manifest.check_cwds(checkout, path)?;
        Ok(manifest)
    }

    /// Returns the text and the permission bits of the manifest at `path`,
    /// after checking that it parses, as [`Manifest::read_text`] does, for a
    /// file that the person named, which must exist.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Manifest::read_text`], and a
    /// [`ManifestProblem::Unreadable`] when no file is at `path`.
    pub fn read_named(path: &Path) -> Result<ManifestCopy, ManifestError> {
        let copy = Self::read_named_unchecked(path)?;
        Self::parse(copy.text(), path)?;
        Ok(copy)
    }

    /// Returns the text and the permission bits of the manifest at `path`, a
    /// file that the person named, without parsing it. It is for the workspace manifest of a
    /// workspace with several checkouts, which refers to the names of
    /// checkouts that exist only once they are cloned, so the caller
    /// checks it with [`Workspace::merged_manifest_with`] after cloning.
    ///
    /// [`Workspace::merged_manifest_with`]: crate::Workspace::merged_manifest_with
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] when the file cannot be read or is
    /// larger than [`MOST_MANIFEST_BYTES`], and a
    /// [`ManifestProblem::Unreadable`] when no file is at `path`.
    pub fn read_named_unchecked(path: &Path) -> Result<ManifestCopy, ManifestError> {
        Self::read_unparsed(path)?.ok_or_else(|| ManifestError {
            path: path.to_path_buf(),
            line: None,
            problem: ManifestProblem::Unreadable {
                message: "no file is at this path".to_owned(),
            },
        })
    }

    /// Returns the text of the manifest at `path`, with the permission bits
    /// of the file that it opened, or `None` when no file is at `path`.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] when the file cannot be read or is
    /// larger than [`MOST_MANIFEST_BYTES`].
    fn read_unparsed(path: &Path) -> Result<Option<ManifestCopy>, ManifestError> {
        let path = path.to_path_buf();
        let unreadable = |error: io::Error| ManifestError {
            path: path.clone(),
            line: None,
            problem: ManifestProblem::Unreadable {
                message: error.to_string(),
            },
        };
        let file = match store::open(&path) {
            Ok(file) => file,
            // A symbolic link that leads nowhere is a file that cannot be
            // read, so the next manifest never takes its place.
            Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::read_link(&path) {
                Ok(target) => {
                    return Err(ManifestError {
                        path,
                        line: None,
                        problem: ManifestProblem::Unreadable {
                            message: format!(
                                "it is a symbolic link to {}, which does not exist",
                                crate::printable::path_in_quotes(&target)
                            ),
                        },
                    });
                }
                Err(_) => return Ok(None),
            },
            Err(error) => return Err(unreadable(error)),
        };
        let metadata = file.metadata().map_err(unreadable)?;
        let mut text = String::new();
        file.take(MOST_MANIFEST_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(unreadable)?;
        if u64::try_from(text.len()).unwrap_or(u64::MAX) > MOST_MANIFEST_BYTES {
            return Err(ManifestError {
                path,
                line: None,
                problem: ManifestProblem::Invalid {
                    message: format!("the manifest is larger than {MOST_MANIFEST_BYTES} bytes"),
                },
            });
        }
        Ok(Some(ManifestCopy::read_from(text, &metadata)))
    }

    /// Returns the text of the manifest at `path`, or `None` when no file
    /// is at `path`, after checking that it parses. `mxv new` copies a
    /// file it reads this way into a new workspace.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] when the file cannot be read, is larger
    /// than [`MOST_MANIFEST_BYTES`], or fails as [`Manifest::parse`] does.
    pub fn read_text(path: &Path) -> Result<Option<String>, ManifestError> {
        let Some(copy) = Self::read_unparsed(path)? else {
            return Ok(None);
        };
        Self::parse(copy.text(), path)?;
        Ok(Some(copy.text().to_owned()))
    }

    /// Checks that each process's `cwd` and each task's `dir` that exists
    /// in `checkout` stays inside it once symbolic links are resolved. One
    /// that does not exist is left for the command that starts it to
    /// report.
    fn check_cwds(&self, checkout: &Path, path: &Path) -> Result<(), ManifestError> {
        let Ok(root) = checkout.canonicalize() else {
            return Ok(());
        };
        for (name, process) in &self.processes {
            if let Ok(resolved) = checkout.join(&process.cwd).canonicalize()
                && !resolved.starts_with(&root)
            {
                return Err(ManifestError {
                    path: path.to_path_buf(),
                    line: None,
                    problem: ManifestProblem::Invalid {
                        message: format!(
                            "the cwd {} of {name_q} leaves the repository through a symbolic link to {}",
                            quoted_path(&process.cwd),
                            crate::printable::path_in_quotes(&resolved),
                            name_q = quoted(name.as_str())
                        ),
                    },
                });
            }
        }
        for (name, task) in &self.tasks {
            if let Ok(resolved) = checkout.join(&task.dir).canonicalize()
                && !resolved.starts_with(&root)
            {
                return Err(ManifestError {
                    path: path.to_path_buf(),
                    line: None,
                    problem: ManifestProblem::Invalid {
                        message: format!(
                            "the dir {} of the task {name_q} leaves the repository through a symbolic link to {}",
                            quoted_path(&task.dir),
                            crate::printable::path_in_quotes(&resolved),
                            name_q = quoted(name.as_str())
                        ),
                    },
                });
            }
        }
        Ok(())
    }
}
