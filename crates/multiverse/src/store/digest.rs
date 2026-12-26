//! The store's SHA-256 digest of a file, and the lowercase hex that digests
//! are written in.

use std::fs::{File, Metadata};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use super::open;
use crate::error::Error;

/// Returns the SHA-256 digest of the file at `path` in lowercase hex.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when the file cannot be read.
pub(crate) fn file_digest(path: &Path) -> Result<String, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: path.to_path_buf(),
        source,
    };
    let mut file = open(path).map_err(unreadable)?;
    read_digest(&mut file).map_err(unreadable)
}

/// The facts of a file that replacing it or writing to it changes: its
/// device, inode, size, modification time and change time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    /// The device that holds the file.
    device: u64,
    /// The file's inode on that device.
    inode: u64,
    /// Its size in bytes.
    size: u64,
    /// Its modification time, in seconds and nanoseconds.
    modified: (i64, i64),
    /// Its change time, in seconds and nanoseconds.
    changed: (i64, i64),
}

impl FileStamp {
    /// Returns the stamp of a file whose metadata is `metadata`.
    fn of(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

/// Returns the stamp of the file at `path`, after any symbolic link, or
/// `None` when it cannot be read.
pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path)
        .ok()
        .map(|metadata| FileStamp::of(&metadata))
}

/// Returns the SHA-256 digest of the bytes it read from the file at
/// `path`, in lowercase hex, with the stamp the file had before the read.
/// When the file changed while it was read, the stamp is `None`, and the
/// digest is that of the bytes read, which can differ from the file as it
/// is now. The file is not read again.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when the file cannot be read.
pub(crate) fn stamped_file_digest(path: &Path) -> Result<(String, Option<FileStamp>), Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: path.to_path_buf(),
        source,
    };
    let mut file = open(path).map_err(unreadable)?;
    let before = FileStamp::of(&file.metadata().map_err(unreadable)?);
    let digest = read_digest(&mut file).map_err(unreadable)?;
    let after = FileStamp::of(&file.metadata().map_err(unreadable)?);
    Ok((digest, (before == after).then_some(before)))
}

/// Returns the SHA-256 digest of what is left to read of `file`, in
/// lowercase hex.
fn read_digest(file: &mut File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex_digest(&hasher.finalize()));
        }
        hasher.update(buffer.get(..count).unwrap_or_default());
    }
}

/// Returns `bytes` in lowercase hex.
pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
