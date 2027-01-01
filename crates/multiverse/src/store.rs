//! The state store, which is the one module that writes durable files
//! (DUR-1), and the one module that calls the standard library's
//! `fs::read`, `fs::read_to_string`, `fs::read_dir` and `File::open`
//! (BASE-5). Other modules still read metadata, such as with
//! `fs::metadata`, directly.
//!
//! This file holds the small operations on one file or directory, and the
//! locks. `store/records.rs` and `store/read_records.rs` keep one JSON
//! record for each workspace, named after the workspace, in one directory,
//! and `store/replace.rs` writes a whole file in one step, such as a
//! record or a workspace's `AGENTS.md`. `store/kept.rs` holds what was at a
//! path before such a write, so a command that fails can put it back.
//!
//! The advisory locks keep two mxv commands from starting
//! or stopping one workspace's app, or allocating ports, at the same time.
//! A lock is crumbkit-durable's [`PathLock`], an exclusive `flock` on a
//! file. The operating system releases it when the file closes, which
//! happens when the [`Lock`] drops or the process that holds it ends, so a
//! crashed mxv leaves no stale lock.
//!
//! The rest of multiverse reads files through [`read`], [`read_to_string`],
//! [`read_dir`] and [`open`], which call the standard library's functions
//! of the same names unchanged.
//!
//! [`replace_file`] and [`lock`] call crumbkit-durable. The other writes
//! stay in the store, because crumbkit-durable has no create-if-absent, no
//! streamed write and no permission bits other than 0600 and the umask's.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crumbkit_durable::{LockError, PathLock};

use crate::clock;
use crate::error::Error;

mod digest;
mod kept;
mod listing;
mod read_records;
mod records;
mod replace;
#[cfg(test)]
mod tests;

pub(crate) use digest::{bytes_digest, hex_digest};
pub(crate) use kept::Kept;
pub(crate) use listing::{entries_if_present, relative_entry};
pub use read_records::{MOST_RECORD_BYTES, Records};
pub use records::{Created, Store};
pub(crate) use replace::{copy_index, replace_file, replace_file_as, temp_of, write_file_with};

/// Reads the whole file at `path`, as [`fs::read`] does.
///
/// # Errors
///
/// Returns the error of [`fs::read`], such as `NotFound` when no file is at
/// `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/multiverse/src/store.rs is the file-system owner, and it reads and opens files (BASE-5)"
)]
pub(crate) fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Reads the whole file at `path` as UTF-8 text, as [`fs::read_to_string`]
/// does.
///
/// # Errors
///
/// Returns the error of [`fs::read_to_string`], such as `NotFound` when no
/// file is at `path` and `InvalidData` when the file is not UTF-8.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/multiverse/src/store.rs is the file-system owner, and it reads and opens files (BASE-5)"
)]
pub(crate) fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    fs::read_to_string(path)
}

/// Returns an iterator over the entries of the directory `path`, as
/// [`fs::read_dir`] does.
///
/// # Errors
///
/// Returns the error of [`fs::read_dir`], such as `NotFound` when no
/// directory is at `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/multiverse/src/store.rs is the file-system owner, and it reads and opens files (BASE-5)"
)]
pub(crate) fn read_dir(path: impl AsRef<Path>) -> io::Result<fs::ReadDir> {
    fs::read_dir(path)
}

/// Opens the file or directory at `path` for reading, as [`File::open`]
/// does.
///
/// # Errors
///
/// Returns the error of [`File::open`], such as `NotFound` when nothing is
/// at `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/multiverse/src/store.rs is the file-system owner, and it reads and opens files (BASE-5)"
)]
pub(crate) fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(path)
}

/// The result of opening and reading a regular file without following symlinks.
pub(crate) enum RegularFile {
    /// No entry exists at the path.
    Missing,
    /// The entry is a symbolic link, directory, FIFO, or other non-regular file.
    NotRegular,
    /// A regular file, with its bytes and ordinary permission bits (`mode & 0o0777`).
    File { bytes: Vec<u8>, mode: u32 },
}

/// Opens `path` without following symbolic links and without blocking on
/// special files such as FIFOs, verifies that the opened descriptor is a
/// regular file, and reads its bytes and ordinary permission bits (`0o0777`)
/// from that same descriptor.
///
/// # Errors
///
/// Returns an I/O error if opening, inspecting, or reading fails for a reason
/// other than the path being absent or a symlink/directory.
pub(crate) fn read_regular_nofollow(path: &Path) -> io::Result<RegularFile> {
    use rustix::fs::{Mode, OFlags};
    use rustix::io::Errno;
    use std::os::unix::fs::PermissionsExt as _;

    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(RegularFile::Missing),
        Err(Errno::LOOP | Errno::ISDIR) => return Ok(RegularFile::NotRegular),
        Err(errno) => return Err(io::Error::from_raw_os_error(errno.raw_os_error())),
    };
    let mut file = File::from(fd);
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(RegularFile::NotRegular);
    }
    let mode = metadata.permissions().mode() & 0o0777;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(RegularFile::File { bytes, mode })
}

/// Returns the bytes of the regular file at `path`, which something other than
/// mxv owns, or `None` when it cannot be read, is no regular file or holds more
/// than `most` bytes. The open waits for no writer, so a FIFO at `path` does
/// not hold mxv up.
pub(crate) fn read_regular(path: &Path, most: u64) -> Option<Vec<u8>> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = File::from(rustix::fs::open(path, flags, Mode::empty()).ok()?);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let read = file.take(most + 1).read_to_end(&mut bytes).ok()?;
    (u64::try_from(read).ok()? <= most).then_some(bytes)
}

/// Syncs the directory `dir`, so a rename or a removal in it survives a
/// power loss. A platform that cannot open a directory as a file, such as
/// Windows, skips the sync, because it has no other way to sync one.
pub(crate) fn sync_dir(dir: &Path) {
    if let Ok(handle) = open(dir) {
        let _ = handle.sync_all();
    }
}

/// One entry of a directory that [`entries`] lists.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Entry {
    /// The entry's name.
    pub(crate) name: String,
    /// The entry's path.
    pub(crate) path: PathBuf,
    /// Whether the entry is a directory, without following a symbolic link.
    pub(crate) dir: bool,
}

/// Returns each entry of `dir` whose name is text, in name order, or
/// nothing when `dir` does not exist.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when `dir` cannot be read.
pub(crate) fn entries(dir: &Path) -> Result<Vec<Entry>, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    };
    let mut found = Vec::new();
    for entry in entries_if_present(dir).map_err(unreadable)? {
        let dir = entry.file_type().map_err(unreadable)?.is_dir();
        if let Ok(name) = entry.file_name().into_string() {
            found.push(Entry {
                name,
                path: entry.path(),
                dir,
            });
        }
    }
    found.sort();
    Ok(found)
}

/// Makes the directory `path` and its parents when they do not exist, gives
/// `path` the permission bits 0700, and syncs its parent, so the directory
/// survives a power loss and only its owner can read it.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] when the directory cannot be made or its
/// permissions set.
pub(crate) fn private_dir(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt as _;
    let unwritable = |source| Error::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    fs::create_dir_all(path).map_err(unwritable)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(unwritable)?;
    if let Some(parent) = path.parent() {
        sync_dir(parent);
    }
    Ok(())
}

/// Moves the directory or link at `from` to `to` in one rename. The move
/// writes no bytes of its own, so a power loss leaves it at one of the two
/// names.
///
/// # Errors
///
/// Returns the failure of the rename, with the path it could not move.
pub(crate) fn move_aside(from: &Path, to: &Path) -> Result<(), Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store.rs is the module that writes durable files (DUR-1)"
    )]
    let moved = fs::rename(from, to);
    moved.map_err(|source| Error::Unwritable {
        path: from.to_path_buf(),
        source,
    })?;
    if let Some(dir) = to.parent() {
        sync_dir(dir);
    }
    Ok(())
}

/// Sets the modification time of the file at `path` to now, and creates
/// it and its directory when they do not exist. The file holds no bytes,
/// and nothing syncs it, because a time that a power loss takes back only
/// makes the time older.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] when the directory or the file cannot be
/// created, or its time cannot be set.
pub(crate) fn touch_file(path: &Path) -> Result<(), Error> {
    let unwritable = |source| Error::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(unwritable)?;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store.rs is the module that writes durable files (DUR-1)"
    )]
    let opened = OpenOptions::new().create(true).append(true).open(path);
    opened
        .and_then(|file| file.set_modified(clock::wall_now()))
        .map_err(unwritable)
}

/// Creates the empty file at `path` with the permission bits `mode`, and
/// syncs its directory. It never replaces an entry: it returns `false` and
/// changes nothing when something already has the name, which may be a
/// directory or a link.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] when the file cannot be created or its
/// permission bits cannot be set. A file that was created before the
/// failure is removed.
pub(crate) fn create_empty(path: &Path, mode: u32) -> Result<bool, Error> {
    use std::os::unix::fs::PermissionsExt as _;
    let unwritable = |source| Error::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store.rs is the module that writes durable files (DUR-1)"
    )]
    let opened = OpenOptions::new().write(true).create_new(true).open(path);
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => return Err(unwritable(error)),
    };
    // The umask may narrow the bits that `open` gives, so they are set
    // after the file exists.
    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(mode)) {
        let _ = fs::remove_file(path);
        return Err(unwritable(error));
    }
    if let Some(dir) = path.parent() {
        sync_dir(dir);
    }
    Ok(true)
}

/// Returns the permission bits that a new file gets in `dir`, a directory that
/// this creates when it is missing, for a plain file and for an executable one.
/// The umask decides them, and nothing else reads it without changing it.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] when the directory or a file cannot be
/// created.
pub(crate) fn new_file_modes(dir: &Path) -> Result<(u32, u32), Error> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    private_dir(dir)?;
    let probe = |name: &str, mode: u32| {
        let path = dir.join(name);
        #[expect(
            clippy::disallowed_methods,
            reason = "crates/multiverse/src/store.rs is the module that writes durable files (DUR-1)"
        )]
        let opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&path);
        opened
            .and_then(|file| file.metadata())
            .map(|metadata| metadata.permissions().mode() & 0o777)
            .map_err(|source| Error::Unwritable { path, source })
    };
    Ok((probe("plain", 0o666)?, probe("executable", 0o777)?))
}

/// How long a command waits for a lock that another command holds before
/// it fails with [`Error::Busy`].
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// A held lock, which the operating system releases when it drops.
#[derive(Debug)]
#[must_use = "the lock is released when it drops"]
pub(crate) struct Lock {
    /// The held lock, which lasts while its file is open.
    _lock: PathLock,
}

/// Takes the exclusive lock on the file at `path` with crumbkit-durable's
/// [`PathLock`], creating the file with mode 0600, and its directory, when
/// they do not exist. When another holder has the lock, it tries again
/// every 5 ms until `wait` passes. A `wait` of zero tries once. It refuses
/// a symbolic link at `path`.
///
/// # Errors
///
/// Returns [`Error::Busy`] when another holder keeps the lock for all of
/// `wait`, and [`Error::Unwritable`] when the directory or the file cannot
/// be made or opened, or the file cannot be locked.
pub(crate) fn lock(path: &Path, wait: Duration) -> Result<Lock, Error> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|source| Error::Unwritable {
            path: path.to_path_buf(),
            source,
        })?;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store.rs owns file locks and their deadline (DUR-2)"
    )]
    let taken = PathLock::acquire(path, clock::now() + wait);
    match taken {
        Ok(lock) => Ok(Lock { _lock: lock }),
        Err(LockError::Busy { .. }) => Err(Error::Busy {
            path: PathBuf::from(path),
        }),
        Err(LockError::Io { source, .. }) => Err(Error::Unwritable {
            path: path.to_path_buf(),
            source,
        }),
        Err(other) => Err(Error::Unwritable {
            path: path.to_path_buf(),
            source: other.into(),
        }),
    }
}
