//! The secrets that a workspace's manifests name, with the sources they are
//! read from, and the scope of a person's approval of their checks.

use std::path::PathBuf;

use crate::manifest::{HostSource, Manifest, ManifestError, ManifestProblem, Secret};
use crate::record::Workspace;

impl Workspace {
    /// Returns the text that scopes a person's approval of this workspace's
    /// check commands: the repositories of its checkouts, in order of path.
    #[must_use]
    pub fn approval_scope(&self) -> String {
        let mut sources: Vec<String> = self
            .checkouts
            .iter()
            .map(|checkout| checkout.source.display().to_string())
            .collect();
        sources.sort();
        sources.join("\n")
    }

    /// Returns each secret that the workspace's manifest files declare,
    /// with the directory its check runs in, in name order. A workspace
    /// with several checkouts reads the workspace manifest and each
    /// checkout's own `mxv.toml`, and a secret that two files declare
    /// with the same check and sign-in command appears once. A name that
    /// two files declare with different commands is an error.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file.
    pub fn secrets(&self) -> Result<Vec<(String, Secret, PathBuf)>, ManifestError> {
        let mut found: Vec<(String, Secret, PathBuf)> = Vec::new();
        for (manifest, dir) in self.secret_files()? {
            for (name, secret) in manifest.secrets {
                match found.iter().find(|(known, _, _)| *known == name) {
                    None => found.push((name, secret, dir.clone())),
                    Some((_, known, _)) if *known == secret => {}
                    Some(_) => {
                        return Err(ManifestError {
                            path: dir,
                            line: None,
                            problem: ManifestProblem::Invalid {
                                message: format!(
                                    "the secret {name} is declared with different commands in two manifests"
                                ),
                            },
                        });
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(found)
    }

    /// Returns each `[secrets.*]` table with a source that the workspace's
    /// manifest files declare, with the path of its file, in name
    /// order, as [`Workspace::secrets`] reads the files. A table that two
    /// files declare with the same source appears once, and a name that
    /// two files give different sources appears once for each, because
    /// each checkout's table applies to its own units.
    ///
    /// # Errors
    ///
    /// Returns the [`ManifestError`] of a file.
    pub fn secret_sources(&self) -> Result<Vec<(String, HostSource, PathBuf)>, ManifestError> {
        let mut found: Vec<(String, HostSource, PathBuf)> = Vec::new();
        for (manifest, dir) in self.secret_files()? {
            for (name, source) in manifest.secret_sources.into_values().flatten() {
                if !found
                    .iter()
                    .any(|(known, same, _)| *known == name && *same == source)
                {
                    found.push((name, source, dir.join(&*self.names.file)));
                }
            }
        }
        found.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(found)
    }

    /// Returns the manifest files that declare the workspace's secrets,
    /// each with its directory: the workspace manifest and each
    /// checkout's own `mxv.toml` of a workspace with several checkouts,
    /// and the one manifest of any other.
    fn secret_files(&self) -> Result<Vec<(Manifest, PathBuf)>, ManifestError> {
        let mut files: Vec<(Manifest, PathBuf)> = Vec::new();
        if self.has_several_checkouts() {
            if let Some(manifest) = self.workspace_manifest()? {
                files.push((manifest, self.path.clone()));
            }
            for checkout in &self.checkouts {
                if let Some(manifest) = Manifest::read_as(&checkout.path, &self.names)? {
                    files.push((manifest, checkout.path.clone()));
                }
            }
        } else if let Some(manifest) = self.manifest()? {
            files.push((manifest, self.manifest_root().to_path_buf()));
        }
        Ok(files)
    }
}
