//! Copying and restoring a workspace's own `mxv.toml` file beside `archive.json`.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use crate::archive::{Archive, Archives, MANIFEST_COPY};
use crate::error::Error;
use crate::record::Workspace;
use crate::store;

/// Copies the workspace's own `mxv.toml` (when it is a regular file, not a
/// symlink) into the archive directory and records its SHA-256 digest and mode
/// on `archive`.
pub(in crate::archive) fn copy_in(
    archives: &Archives,
    archive: &mut Archive,
    workspace: &Workspace,
) -> Result<(), Error> {
    let manifest = workspace.manifest_file();
    if manifest == workspace.path {
        return Ok(());
    }
    let metadata = match fs::symlink_metadata(&manifest) {
        Ok(metadata) if metadata.file_type().is_file() => metadata,
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: manifest,
                source,
            });
        }
    };
    let bytes = store::read(&manifest).map_err(|source| Error::StateUnreadable {
        path: manifest,
        source,
    })?;
    let digest = store::bytes_digest(&bytes);
    let target = archives.dir_of(&archive.name).join(MANIFEST_COPY);
    store::replace_file(&target, &bytes)?;
    archive.manifest = Some(digest);
    archive.manifest_mode = Some(metadata.permissions().mode() & 0o7777);
    Ok(())
}

/// Reports whether the workspace's own `mxv.toml` changed after [`copy_in`].
pub(in crate::archive) fn changed(archive: &Archive, workspace: &Workspace) -> Result<bool, Error> {
    let manifest = workspace.manifest_file();
    if manifest == workspace.path {
        return Ok(false);
    }
    let metadata = match fs::symlink_metadata(&manifest) {
        Ok(metadata) if metadata.file_type().is_file() => Some(metadata),
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: manifest,
                source,
            });
        }
    };
    let Some(metadata) = metadata else {
        return Ok(archive.manifest.is_some());
    };
    let Some(expected) = &archive.manifest else {
        return Ok(true);
    };
    let mode = metadata.permissions().mode() & 0o7777;
    if archive.manifest_mode != Some(mode) {
        return Ok(true);
    }
    let bytes = store::read(&manifest).map_err(|source| Error::StateUnreadable {
        path: manifest,
        source,
    })?;
    Ok(store::bytes_digest(&bytes) != *expected)
}

/// Writes the saved workspace manifest back to `target`, verifying its digest
/// against `archive.manifest`.
pub(in crate::archive) fn write_back(
    archives: &Archives,
    archive: &Archive,
    target: &Path,
) -> Result<(), Error> {
    let Some(expected) = &archive.manifest else {
        return Ok(());
    };
    let saved = archives.dir_of(&archive.name).join(MANIFEST_COPY);
    let bytes = store::read(&saved).map_err(|source| Error::StateUnreadable {
        path: saved.clone(),
        source,
    })?;
    if store::bytes_digest(&bytes) != *expected {
        return Err(Error::StateUnreadable {
            path: saved,
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                "saved workspace manifest digest does not match archive record",
            ),
        });
    }
    store::replace_file(target, &bytes)?;
    if let Some(mode) = archive.manifest_mode {
        fs::set_permissions(target, fs::Permissions::from_mode(mode & 0o7777)).map_err(
            |source| Error::Unwritable {
                path: target.to_path_buf(),
                source,
            },
        )?;
    }
    Ok(())
}
