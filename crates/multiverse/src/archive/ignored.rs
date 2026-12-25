//! The ignored files of a workspace, such as `.env`, that `mxv archive`
//! keeps in a private tar file and `mxv restore` writes back.
//!
//! The tar file is `ignored.tar` in the archive's data directory. The file
//! has the permission bits 0600 and its directory 0700, so only the person
//! who ran mxv can read them, because the files can hold secrets. Each tar
//! entry holds a path relative to the workspace's directory, the bytes of a
//! file or the target of a symbolic link, and the permission bits. The tar
//! is not compressed. The archive record lists each entry as an
//! [`IgnoredEntry`], with the SHA-256 digest of its bytes, so a compare
//! after the checkouts move aside and a restore check the entries without
//! trusting the tar.
//!
//! [`keep`] writes the tar in one step through the store, so a run that
//! stops partway leaves only a temporary file, which the next run removes.
//! [`changed`] names each original that differs from its entry. [`restore()`]
//! checks every entry against the tar before it writes any of them, and
//! never writes over a path that the rebuilt checkout already holds.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::error::Error;
use crate::store;

mod restore;
#[cfg(test)]
mod tests;

pub(crate) use restore::{IgnoredRefusal, restore};
use restore::{each_entry, whole_entries};

/// The name of the tar file in an archive's data directory.
pub(crate) const IGNORED_TAR: &str = "ignored.tar";

/// The permission bits of the tar file.
const TAR_MODE: u32 = 0o600;

/// What one kept ignored entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IgnoredKind {
    /// A regular file, whose bytes the tar holds.
    File,
    /// A symbolic link, whose target the tar holds.
    Link,
}

/// One ignored file or symbolic link that an archive keeps. The record
/// names it and holds none of its contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct IgnoredEntry {
    /// The entry's path, relative to the workspace's directory, such as
    /// `app/.env`.
    pub path: String,
    /// Whether the entry is a file or a link.
    pub kind: IgnoredKind,
    /// The number of bytes of a file, or of a link's target.
    pub size: u64,
    /// The permission bits.
    pub mode: u32,
    /// The SHA-256 digest of a file's bytes, or of a link's target, in
    /// lowercase hex.
    pub digest: String,
}

impl IgnoredEntry {
    /// Returns the folder of the checkout that held the entry: the first
    /// name of its path, such as `app` of `app/.env`.
    #[must_use]
    pub fn folder(&self) -> &str {
        self.path.split('/').next().unwrap_or_default()
    }
}

/// One ignored file or symbolic link of a checkout that an archive plans
/// to keep.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IgnoredSource {
    /// The checkout's folder.
    pub folder: String,
    /// The entry's path, relative to the checkout, such as `.env`.
    pub path: String,
    /// The number of bytes of a file, or 0 for a link.
    pub bytes: u64,
}

impl IgnoredSource {
    /// Returns the entry at `path` in the checkout `folder`, of `bytes`.
    #[must_use]
    pub const fn new(folder: String, path: String, bytes: u64) -> Self {
        Self {
            folder,
            path,
            bytes,
        }
    }

    /// Returns the path under which the archive keeps the entry, relative
    /// to the workspace's directory, such as `app/.env`.
    #[must_use]
    pub fn archived(&self) -> String {
        format!("{}/{}", self.folder, self.path)
    }
}

/// Returns each of `sources`, whose checkout is at `dir`, as its archived
/// path and where it lies on the disk.
pub(crate) fn on_disk(sources: &[IgnoredSource], dir: &Path) -> Vec<(String, PathBuf)> {
    sources
        .iter()
        .map(|source| (source.archived(), dir.join(&source.path)))
        .collect()
}

/// Writes each of `sources`, a path relative to the workspace's directory
/// with where the entry lies on the disk, into the tar file in `dir`, and
/// returns the entries in the order of `sources`. It makes `dir` with the
/// permission bits 0700 when it does not exist, and replaces a tar that an
/// earlier run wrote. The digests come from the bytes written into the tar.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when a source cannot be read, is not
/// a file or a link, or changes size while it is read, and
/// [`Error::Unwritable`] when the tar cannot be written.
#[cfg(test)]
pub(crate) fn keep(dir: &Path, sources: &[(String, PathBuf)]) -> Result<Vec<IgnoredEntry>, Error> {
    keep_carrying(dir, sources, &[])
}

/// Writes each of `sources` into the tar file in `dir`, as [`keep`] does,
/// and carries over each of `carried` that the tar an earlier run wrote in
/// `dir` still holds whole, unless a source already has its path. A run
/// that finishes an archive uses it after a checkout is retired, when the
/// checkout's files exist only in the tar. A carried entry that the old tar
/// no longer holds whole is not written into the new tar but stays in the
/// returned list, so the record still names it and a restore reports it as
/// damaged, or as lost under force. Returns the sources' entries, then the
/// carried ones that the new tar holds, then the carried ones it does not.
///
/// # Errors
///
/// Returns the errors of [`keep`].
pub(crate) fn keep_carrying(
    dir: &Path,
    sources: &[(String, PathBuf)],
    carried: &[IgnoredEntry],
) -> Result<Vec<IgnoredEntry>, Error> {
    store::private_dir(dir)?;
    let tar = dir.join(IGNORED_TAR);
    let carried: Vec<IgnoredEntry> = carried
        .iter()
        .filter(|entry| !sources.iter().any(|(path, _)| *path == entry.path))
        .cloned()
        .collect();
    let whole = whole_entries(&tar, &carried)?;
    let (carried, damaged): (Vec<IgnoredEntry>, Vec<IgnoredEntry>) = carried
        .into_iter()
        .partition(|entry| whole.contains(&entry.path));
    let mut kept = Vec::with_capacity(sources.len() + carried.len() + damaged.len());
    store::write_file_with(&tar, TAR_MODE, |file| {
        let unwritable = |source| Error::Unwritable {
            path: tar.clone(),
            source,
        };
        let mut builder = tar::Builder::new(file);
        for (path, on_disk) in sources {
            kept.push(append(&mut builder, path, on_disk)?);
        }
        each_entry(&tar, &carried, |entry, found| {
            if kept.iter().any(|copied| copied.path == entry.path) {
                // The old tar holds the path twice, and one copy suffices.
                return Ok(());
            }
            let mut header = found.header().clone();
            match entry.kind {
                IgnoredKind::Link => {
                    let target = found
                        .link_name()
                        .ok()
                        .flatten()
                        .ok_or_else(|| unwritable(io::ErrorKind::InvalidData.into()))?;
                    builder
                        .append_link(&mut header, &entry.path, &target)
                        .map_err(unwritable)?;
                }
                IgnoredKind::File => {
                    builder
                        .append_data(&mut header, &entry.path, &mut *found)
                        .map_err(unwritable)?;
                }
            }
            kept.push(entry.clone());
            Ok(())
        })?;
        builder.into_inner().map(|_| ()).map_err(unwritable)
    })?;
    // No damaged entry shares a path with a source or a whole carried entry,
    // because `carried` drops the sources' paths before the partition.
    kept.extend(damaged);
    Ok(kept)
}

/// Appends the entry at `on_disk` to `builder` under `path`, and returns
/// its record.
fn append(
    builder: &mut tar::Builder<&mut File>,
    path: &str,
    on_disk: &Path,
) -> Result<IgnoredEntry, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: on_disk.to_path_buf(),
        source,
    };
    let unwritable = |source| Error::Unwritable {
        path: on_disk.to_path_buf(),
        source,
    };
    let metadata = fs::symlink_metadata(on_disk).map_err(unreadable)?;
    let mode = metadata.permissions().mode() & 0o7777;
    let mut header = tar::Header::new_gnu();
    header.set_mode(mode);
    header.set_mtime(0);
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(on_disk).map_err(unreadable)?;
        let bytes = target.as_os_str().as_bytes();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        builder
            .append_link(&mut header, path, &target)
            .map_err(unwritable)?;
        return Ok(IgnoredEntry {
            path: path.to_owned(),
            kind: IgnoredKind::Link,
            size: len(bytes),
            mode,
            digest: store::hex_digest(&Sha256::digest(bytes)),
        });
    }
    let file = store::open(on_disk).map_err(unreadable)?;
    let opened = file.metadata().map_err(unreadable)?;
    if !opened.is_file() {
        return Err(unreadable(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an ignored entry that an archive keeps is a file or a symbolic link",
        )));
    }
    let size = opened.len();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    let mut reader = Hashing::new(file.take(size));
    builder
        .append_data(&mut header, path, &mut reader)
        .map_err(unwritable)?;
    if reader.count != size {
        // A file that shrank while it was read would leave the tar short.
        return Err(unreadable(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the file changed size while the archive read it",
        )));
    }
    Ok(IgnoredEntry {
        path: path.to_owned(),
        kind: IgnoredKind::File,
        size,
        mode,
        digest: reader.digest(),
    })
}

/// Returns the length of `bytes` as a size.
fn len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

/// A reader that takes the SHA-256 digest of the bytes it passes on.
struct Hashing<R> {
    inner: R,
    hasher: Sha256,
    count: u64,
}

impl<R: Read> Hashing<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            count: 0,
        }
    }

    fn digest(self) -> String {
        store::hex_digest(&self.hasher.finalize())
    }
}

impl<R> std::fmt::Debug for Hashing<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Hashing")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        let read = buffer.get(..count).unwrap_or_default();
        self.hasher.update(read);
        self.count = self.count.saturating_add(len(read));
        Ok(count)
    }
}

/// Returns the path of each of `kept` whose original, among `sources`,
/// differs from it in kind, permission bits or bytes, or is gone, in the
/// order of `kept`. An archive refuses rather than delete such a file.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when an original cannot be read.
pub(crate) fn changed(
    kept: &[IgnoredEntry],
    sources: &[(String, PathBuf)],
) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    for entry in kept {
        let Some((_, on_disk)) = sources.iter().find(|(path, _)| *path == entry.path) else {
            found.push(entry.path.clone());
            continue;
        };
        if !matches(entry, on_disk)? {
            found.push(entry.path.clone());
        }
    }
    Ok(found)
}

/// Reports whether the entry at `on_disk` is still what `entry` records.
fn matches(entry: &IgnoredEntry, on_disk: &Path) -> Result<bool, Error> {
    let metadata = match fs::symlink_metadata(on_disk) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: on_disk.to_path_buf(),
                source,
            });
        }
    };
    if metadata.permissions().mode() & 0o7777 != entry.mode {
        return Ok(false);
    }
    let digest = match entry.kind {
        IgnoredKind::Link if metadata.file_type().is_symlink() => {
            let target = fs::read_link(on_disk).map_err(|source| Error::StateUnreadable {
                path: on_disk.to_path_buf(),
                source,
            })?;
            store::hex_digest(&Sha256::digest(target.as_os_str().as_bytes()))
        }
        IgnoredKind::File if metadata.is_file() => store::file_digest(on_disk)?,
        IgnoredKind::File | IgnoredKind::Link => return Ok(false),
    };
    Ok(digest == entry.digest)
}
