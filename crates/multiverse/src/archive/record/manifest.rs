//! Copying and restoring a workspace's own `mxv.toml` file beside `archive.json`.

use std::io;
use std::path::Path;

use crate::archive::{Archive, Archives, MANIFEST_COPY};
use crate::error::Error;
use crate::record::Workspace;
use crate::store::{self, RegularFile};

/// Copies the workspace's own `mxv.toml` (when it is a regular file, not a
/// symlink) into the archive directory and records its SHA-256 digest and
/// ordinary permission bits (`0o0777`) on `archive`.
pub(in crate::archive) fn copy_in(
    archives: &Archives,
    archive: &mut Archive,
    workspace: &Workspace,
) -> Result<(), Error> {
    let manifest = workspace.manifest_file();
    if manifest == workspace.path {
        return Ok(());
    }
    let (bytes, mode) = match store::read_regular_nofollow(&manifest) {
        Ok(RegularFile::File { bytes, mode }) => (bytes, mode),
        Ok(RegularFile::Missing | RegularFile::NotRegular) => return Ok(()),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: manifest,
                source,
            });
        }
    };
    let digest = store::bytes_digest(&bytes);
    let target = archives.dir_of(&archive.name).join(MANIFEST_COPY);
    store::replace_file_as(&target, &bytes, 0o600)?;
    archive.manifest = Some(digest);
    archive.manifest_mode = Some(mode & 0o0777);
    Ok(())
}

/// Reports whether the workspace's own `mxv.toml` changed after [`copy_in`].
pub(in crate::archive) fn changed(archive: &Archive, workspace: &Workspace) -> Result<bool, Error> {
    let manifest = workspace.manifest_file();
    if manifest == workspace.path {
        return Ok(false);
    }
    let found = match store::read_regular_nofollow(&manifest) {
        Ok(RegularFile::File { bytes, mode }) => Some((bytes, mode)),
        Ok(RegularFile::Missing | RegularFile::NotRegular) => None,
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: manifest,
                source,
            });
        }
    };
    let Some((bytes, mode)) = found else {
        return Ok(archive.manifest.is_some());
    };
    let Some(expected) = &archive.manifest else {
        return Ok(true);
    };
    if archive.manifest_mode.map(|saved| saved & 0o0777) != Some(mode & 0o0777) {
        return Ok(true);
    }
    Ok(store::bytes_digest(&bytes) != *expected)
}

/// Writes the saved workspace manifest back to `target`, verifying that the
/// saved copy is a regular file matching `archive.manifest` and setting its
/// ordinary permission bits (`0o0777`) on the temporary file before atomic
/// replacement.
pub(in crate::archive) fn write_back(
    archives: &Archives,
    archive: &Archive,
    target: &Path,
) -> Result<(), Error> {
    let Some(expected) = &archive.manifest else {
        return Ok(());
    };
    let saved = archives.dir_of(&archive.name).join(MANIFEST_COPY);
    let bytes = match store::read_regular_nofollow(&saved) {
        Ok(RegularFile::File { bytes, .. }) => bytes,
        Ok(RegularFile::Missing) => {
            return Err(Error::StateUnreadable {
                path: saved,
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "saved workspace manifest is missing",
                ),
            });
        }
        Ok(RegularFile::NotRegular) => {
            return Err(Error::StateUnreadable {
                path: saved,
                source: io::Error::new(
                    io::ErrorKind::InvalidData,
                    "saved workspace manifest is not a regular file",
                ),
            });
        }
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: saved,
                source,
            });
        }
    };
    if store::bytes_digest(&bytes) != *expected {
        return Err(Error::StateUnreadable {
            path: saved,
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                "saved workspace manifest digest does not match archive record",
            ),
        });
    }
    let mode = archive.manifest_mode.map_or(0o644, |saved| saved & 0o0777);
    store::replace_file_as(target, &bytes, mode)
}
