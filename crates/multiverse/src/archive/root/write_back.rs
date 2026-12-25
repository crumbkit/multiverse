//! What an archive's copy of the extra entries is used for: comparing the
//! originals with it before they are deleted, deleting them, and writing the
//! entries back on a restore.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::{Owner, RootEntry, RootKind, is_regular, lost_name, scan};
use crate::archive::ignored::IGNORED_TAR;
use crate::archive::{Archive, Archives, MANIFEST_COPY, ROOT_DIR};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::Workspace;
use crate::store;

/// Returns one sentence for each difference between the workspace's
/// directory and what `archive` copied from it, so a file that changed
/// after its copy is not deleted.
pub(in crate::archive) fn differences(
    archive: &Archive,
    workspace: &Workspace,
    generated: &[String],
    host: Owner<'_>,
) -> Result<Vec<String>, Error> {
    let scanned = scan(workspace, generated, host)?;
    let mut found = Vec::new();
    for entry in &scanned.entries {
        let Some(copied) = archive.root.iter().find(|kept| kept.path == entry.path) else {
            found.push(format!("new path: {}", in_quotes(&entry.path)));
            continue;
        };
        let same = match (&entry.kind, &copied.kind) {
            (RootKind::File { mode, .. }, RootKind::File { digest, mode: kept }) => {
                mode == kept && store::file_digest(&workspace.path.join(&entry.path))? == *digest
            }
            (kept, other) => kept == other,
        };
        if !same {
            found.push(format!(
                "path changed after its copy: {}",
                in_quotes(&entry.path)
            ));
        }
    }
    found.extend(
        scanned
            .special
            .iter()
            .filter(|special| !archive.lost.contains(&lost_name(special)))
            .map(|special| format!("new path: {}", in_quotes(&special.name))),
    );
    found.extend(
        scanned
            .blocked
            .iter()
            .map(|path| format!("path cannot be read: {}", in_quotes(path))),
    );
    let manifest = workspace.manifest_file();
    if !workspace.path.eq(&manifest)
        && is_regular(&manifest)
        && archive.manifest.as_ref() != Some(&store::file_digest(&manifest)?)
    {
        found.push(format!(
            "path changed after its copy: {}",
            host.host.manifest_file()
        ));
    }
    Ok(found)
}

/// Deletes the extra entries of `workspace` that `archive` recorded,
/// children before their parents, and each entry that it could not copy and
/// recorded as lost. A directory that holds something new stays.
pub(in crate::archive) fn delete_originals(
    archive: &Archive,
    workspace: &Workspace,
    generated: &[String],
    host: Owner<'_>,
) -> Result<(), Error> {
    for special in scan(workspace, generated, host)?.special {
        if archive.lost.contains(&lost_name(&special)) {
            fs::remove_file(&special.path).map_err(|source| Error::Unwritable {
                path: special.path.clone(),
                source,
            })?;
        }
    }
    delete_entries(&archive.root, &workspace.path)
}

/// Deletes each of `entries` below `root`, children before their parents.
pub(in crate::archive) fn delete_entries(entries: &[RootEntry], root: &Path) -> Result<(), Error> {
    for entry in entries.iter().rev() {
        let path = root.join(&entry.path);
        let removed = match entry.kind {
            RootKind::Directory { .. } => fs::remove_dir(&path),
            RootKind::File { .. } | RootKind::Link { .. } => fs::remove_file(&path),
        };
        match removed {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(source) => return Err(Error::Unwritable { path, source }),
        }
    }
    Ok(())
}

impl Archives {
    /// Returns where `archive` keeps the tar of its ignored files, whether or
    /// not the tar is there.
    #[must_use]
    pub fn tar_of(&self, archive: &Archive) -> PathBuf {
        self.data_of(&archive.id).join(IGNORED_TAR)
    }

    /// Returns where `archive` keeps its copy of the file `path`, which is
    /// relative to the workspace's directory, as
    /// [`RestoreRefusal::RootFileChanged`](crate::RestoreRefusal::RootFileChanged)
    /// names it. The restore compares the file at this path with its digest.
    #[must_use]
    pub fn copy_of(&self, archive: &Archive, path: &str) -> PathBuf {
        let dir = self.dir_of(&archive.name);
        if archive.manifest.is_some() && path == self.host().manifest_file() {
            dir.join(MANIFEST_COPY)
        } else {
            dir.join(ROOT_DIR).join(path)
        }
    }
}

/// Returns the path of the first file of `archive` whose bytes in the
/// archive's directory differ from its recorded digest, or `None` when each
/// one matches.
pub(in crate::archive) fn first_changed(
    archives: &Archives,
    archive: &Archive,
) -> Result<Option<String>, Error> {
    let same = |path: &Path, digest: &str| -> Result<bool, Error> {
        match store::file_digest(path) {
            Ok(found) => Ok(found == digest),
            Err(Error::StateUnreadable { source, .. })
                if source.kind() == io::ErrorKind::NotFound =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    };
    if let Some(digest) = &archive.manifest
        && !same(
            &archives.copy_of(archive, archives.host().manifest_file()),
            digest,
        )?
    {
        return Ok(Some(archives.host().manifest_file().to_owned()));
    }
    for entry in &archive.root {
        if let RootKind::File { digest, .. } = &entry.kind
            && !same(&archives.copy_of(archive, &entry.path), digest)?
        {
            return Ok(Some(entry.path.clone()));
        }
    }
    Ok(None)
}

/// Writes the workspace manifest and the extra entries of `archive` back
/// into its workspace's directory `root`, parents before their children.
pub(in crate::archive) fn write_back(
    archives: &Archives,
    archive: &Archive,
    root: &Path,
    manifest: &Path,
) -> Result<(), Error> {
    let dir = archives.dir_of(&archive.name);
    if archive.manifest.is_some() {
        let mode = archive.manifest_mode.unwrap_or(0o644);
        store::copy_file(&dir.join(MANIFEST_COPY), manifest, mode)?;
    }
    for entry in &archive.root {
        let to = root.join(&entry.path);
        let unwritable = |source| Error::Unwritable {
            path: to.clone(),
            source,
        };
        match &entry.kind {
            RootKind::File { mode, .. } => {
                store::copy_file(&dir.join(ROOT_DIR).join(&entry.path), &to, *mode)?;
            }
            RootKind::Directory { mode } => {
                fs::create_dir(&to).map_err(unwritable)?;
                fs::set_permissions(&to, fs::Permissions::from_mode(*mode)).map_err(unwritable)?;
            }
            RootKind::Link { target } => {
                std::os::unix::fs::symlink(target, &to).map_err(unwritable)?;
            }
        }
    }
    Ok(())
}
