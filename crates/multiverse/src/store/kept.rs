//! What was at a path before mxv replaced it, so a command that fails can
//! put it back.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use rustix::fs::{Mode, OFlags};

use super::{open, replace_file_as};
use crate::error::Error;

/// What was at a path: a regular file, or nothing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Nothing was there.
    Nothing,
    /// A regular file.
    File {
        /// Its bytes.
        bytes: Vec<u8>,
        /// Its permission bits, with the set-user, set-group and sticky bits.
        mode: u32,
    },
}

impl Kept {
    /// Returns what is at `path`, or `None` when it is something other than
    /// a regular file of at most `most` bytes that mxv can read. It follows
    /// no symbolic link at `path`, and its open waits for no writer of a
    /// FIFO.
    pub(crate) fn unlinked(path: &Path, most: u64) -> Option<Self> {
        let flags =
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let file = match rustix::fs::open(path, flags, Mode::empty()) {
            Ok(file) => File::from(file),
            Err(rustix::io::Errno::NOENT) => return Some(Self::Nothing),
            Err(_) => return None,
        };
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        let read = file
            .take(most.saturating_add(1))
            .read_to_end(&mut bytes)
            .ok()?;
        (u64::try_from(read).ok()? <= most).then(|| Self::File {
            bytes,
            mode: metadata.permissions().mode() & 0o7777,
        })
    }

    /// Returns the file that `path` leads to, also through a symbolic link.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when something is at `path` and
    /// mxv cannot read it.
    pub(crate) fn followed(path: &Path) -> Result<Self, Error> {
        let unreadable = |source| Error::StateUnreadable {
            path: path.to_path_buf(),
            source,
        };
        let mut file = match open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Nothing),
            Err(error) => return Err(unreadable(error)),
        };
        let mode = file.metadata().map_err(unreadable)?.permissions().mode() & 0o7777;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(unreadable)?;
        Ok(Self::File { bytes, mode })
    }

    /// Makes `path` what it was: it writes the file with its bytes and its
    /// permission bits, or removes the file that is there now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the file cannot be written or
    /// removed.
    pub(crate) fn put_back(&self, path: &Path) -> Result<(), Error> {
        match self {
            Self::File { bytes, mode } => replace_file_as(path, bytes, *mode),
            Self::Nothing => match fs::remove_file(path) {
                Err(source) if source.kind() != io::ErrorKind::NotFound => Err(Error::Unwritable {
                    path: path.to_path_buf(),
                    source,
                }),
                _ => Ok(()),
            },
        }
    }
}
