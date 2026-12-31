//! The store of run records, which is the one module of phase that writes
//! durable files (DUR-1), takes file locks (DUR-2), and opens files and
//! directories to read them (BASE-5). This file holds those file operations.
//! The `runs` module keeps the record of a run with them, and the `journal`
//! and `ending` modules write each step of a start and of a stop.
//!
//! This follows multiverse's state store.

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crumbkit_durable::{LockError, Mode, PathLock, WriteStep};
use rustix::fs::{CWD, Mode as FileMode, OFlags, openat};

use crate::clock::deadline_in;
use crate::error::PhaseError;

mod ending;
mod journal;
mod runs;
#[cfg(test)]
mod tests;

pub(crate) use journal::Journal;
#[cfg(test)]
pub(crate) use runs::WRITES;
pub(crate) use runs::{RunStore, Written};

/// Why [`replace_file`] did not finish.
#[derive(Debug)]
pub(crate) enum Unreplaced {
    /// A step before the rename failed, so the target is unchanged and the
    /// temporary file is gone.
    Unchanged(PhaseError),
    /// The directory sync after the rename failed, so the target already
    /// holds the new bytes, and after a power loss it may hold the old ones.
    Unsynced(PhaseError),
}

impl Unreplaced {
    /// Returns the error, whichever step failed.
    pub(crate) fn into_error(self) -> PhaseError {
        match self {
            Self::Unchanged(error) | Self::Unsynced(error) => error,
        }
    }
}

/// Writes `bytes` over `target` in one step with crumbkit-durable's
/// `write_atomically`: a temporary file `.<name>.<pid>.<n>.tmp` beside it
/// with mode 0600, synced, renamed over `target`, and then the directory
/// synced, so a reader sees the old file or the new one and never part of
/// one. The temporary file is created anew, so the write never follows a
/// symbolic link, and a name that a crash left is skipped and left alone. A
/// file system that cannot sync a directory, which refuses with EINVAL,
/// ENOTSUP or ENOSYS, counts as synced.
///
/// # Errors
///
/// Returns [`Unreplaced::Unchanged`] with [`PhaseError::StateUnwritable`]
/// when a step before the rename fails, and [`Unreplaced::Unsynced`] when
/// the directory sync fails.
pub(crate) fn replace_file(target: &Path, bytes: &[u8]) -> Result<(), Unreplaced> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/record/store.rs is the module of phase that writes durable files (DUR-1)"
    )]
    let written = crumbkit_durable::write_atomically(target, bytes, Mode::Private);
    written.map_err(|error| {
        let unsynced = error.step == WriteStep::SyncDirectory;
        let path = if unsynced {
            target.parent().map_or_else(PathBuf::new, Path::to_path_buf)
        } else {
            error.path
        };
        let failure = PhaseError::StateUnwritable {
            path,
            source: error.source,
        };
        if unsynced {
            Unreplaced::Unsynced(failure)
        } else {
            Unreplaced::Unchanged(failure)
        }
    })
}

/// Takes an exclusive lock on the file `path` with crumbkit-durable's
/// `PathLock`, which creates the file with mode 0600 when it does not exist
/// and refuses a symbolic link. When another holder has it, it tries again
/// every 5 ms until `wait` passes, and stops after the first failed try
/// once `give_up` holds. It returns `None` when the lock stayed held. The
/// operating system releases the lock when the returned lock drops or its
/// process ends.
///
/// # Errors
///
/// Returns [`PhaseError::StateUnwritable`] when the file cannot be opened
/// or locked.
pub(crate) fn take_lock(
    path: &Path,
    wait: Duration,
    give_up: &dyn Fn() -> bool,
) -> Result<Option<PathLock>, PhaseError> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/record/store.rs owns phase's file locks and their deadline (DUR-2)"
    )]
    let taken = PathLock::acquire_unless(path, deadline_in(wait), give_up);
    match taken {
        Ok(lock) => Ok(Some(lock)),
        Err(LockError::Busy { .. }) => Ok(None),
        Err(LockError::Io { source, .. }) => Err(PhaseError::StateUnwritable {
            path: path.to_path_buf(),
            source,
        }),
        Err(other) => Err(PhaseError::StateUnwritable {
            path: path.to_path_buf(),
            source: other.into(),
        }),
    }
}

/// Creates the directory `dir` with mode 0700 when it does not exist, and
/// narrows the mode of one that grants its group or others any access to
/// 0700. It refuses a directory that is a symbolic link or no directory.
///
/// # Errors
///
/// Returns [`PhaseError::StateUnwritable`] when a step fails.
pub(crate) fn secure_dir(dir: &Path) -> Result<(), PhaseError> {
    let unwritable = |source| PhaseError::StateUnwritable {
        path: dir.to_path_buf(),
        source,
    };
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(unwritable)?;
    let metadata = fs::symlink_metadata(dir).map_err(unwritable)?;
    if !metadata.is_dir() {
        return Err(unwritable(io::Error::other(
            "the directory is a symbolic link or no directory",
        )));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(unwritable)?;
    }
    Ok(())
}

/// Opens the file or directory at `path` read-only, as [`File::open`]
/// does. Every read of a file in phase opens it here.
///
/// # Errors
///
/// Returns the error of [`File::open`], such as
/// [`io::ErrorKind::NotFound`] when nothing is at `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/phase/src/record/store.rs is the file-system owner, and it opens files and lists directories (BASE-5)"
)]
pub(crate) fn open(path: impl AsRef<Path>) -> io::Result<File> {
    File::open(path)
}

/// Opens the regular file `path`, relative to the state directory `state_dir`,
/// read-only. It follows no symbolic link below `state_dir`, refuses a file
/// that has another hard link, and its open waits for no writer of a FIFO, so
/// it opens only a file that phase made under that name.
///
/// # Errors
///
/// Returns the error of the open, and an error of its own when something other
/// than a regular file with one link is at `path`.
pub(crate) fn open_unlinked(state_dir: &Path, path: &Path) -> io::Result<File> {
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut dir = openat(CWD, state_dir, folder, FileMode::empty())?;
    for name in path.parent().into_iter().flat_map(Path::components) {
        let flags = folder | OFlags::NOFOLLOW;
        dir = openat(&dir, name.as_os_str(), flags, FileMode::empty())?;
    }
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = File::from(openat(&dir, name, flags, FileMode::empty())?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other("it is no regular file with one link"));
    }
    Ok(file)
}

/// Returns the entries of the directory at `path`, as [`fs::read_dir`]
/// does. Every listing of a directory in phase starts here.
///
/// # Errors
///
/// Returns the error of [`fs::read_dir`], such as
/// [`io::ErrorKind::NotFound`] when nothing is at `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/phase/src/record/store.rs is the file-system owner, and it opens files and lists directories (BASE-5)"
)]
pub(crate) fn read_dir(path: impl AsRef<Path>) -> io::Result<fs::ReadDir> {
    fs::read_dir(path)
}

/// Syncs the directory `dir`, so a rename or a removal in it survives a
/// power loss. Some file systems cannot sync a directory and fail with
/// EINVAL, ENOTSUP or ENOSYS, and there the sync is skipped, as
/// crumbkit-durable skips it after a write, because the rename
/// itself has succeeded.
///
/// # Errors
///
/// Returns [`PhaseError::StateUnwritable`] when the directory cannot be
/// opened or synced for another reason.
pub(crate) fn sync_directory(dir: &Path) -> Result<(), PhaseError> {
    sync_directory_io(dir).map_err(|source| PhaseError::StateUnwritable {
        path: dir.to_path_buf(),
        source,
    })
}

/// Syncs the directory `dir` as [`sync_directory`] does, and returns the
/// error of the open or the sync itself.
///
/// # Errors
///
/// Returns the error of opening or syncing the directory, unless the file
/// system cannot sync a directory.
pub(crate) fn sync_directory_io(dir: &Path) -> io::Result<()> {
    match open(dir).and_then(|handle| handle.sync_all()) {
        Err(error) if cannot_sync_directory(&error) => Ok(()),
        synced => synced,
    }
}

/// Reports whether `error` is how a file system that cannot sync a
/// directory refuses it: EINVAL, ENOTSUP or ENOSYS, the errors that
/// crumbkit-durable's directory sync also skips.
fn cannot_sync_directory(error: &io::Error) -> bool {
    let code = error.raw_os_error();
    code == Some(rustix::io::Errno::INVAL.raw_os_error())
        || code == Some(rustix::io::Errno::NOTSUP.raw_os_error())
        || code == Some(rustix::io::Errno::NOSYS.raw_os_error())
}
