//! Writes a whole file in one step through a temporary file beside it, also
//! from a stream, and finds the temporary files that a stopped write left.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crumbkit_durable::{Mode, WriteStep};
use sha2::{Digest as _, Sha256};

use super::{hex_digest, open, read_dir, sync_dir};
use crate::error::Error;

/// Writes `bytes` to the file at `path`, replacing any file there in one
/// step, with crumbkit-durable's `write_atomically`: it writes the
/// temporary file `.<name>.<pid>.<n>.tmp` beside `path` with the umask's
/// permission bits, syncs it, renames it over `path` and syncs the
/// directory (DUR-1).
///
/// A failed directory sync after the rename counts as success, because
/// `path` already holds `bytes`, and a caller such as [`Store::advance`]
/// must not take the write back in memory while the disk holds it.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] with `path` when a step before the
/// directory sync fails. `path` is then unchanged, and the temporary file
/// is removed.
///
/// [`Store::advance`]: super::Store::advance
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let written = crumbkit_durable::write_atomically(path, bytes, Mode::Umask);
    match written {
        Ok(()) => Ok(()),
        Err(error) if error.step == WriteStep::SyncDirectory => Ok(()),
        Err(error) => Err(Error::Unwritable {
            path: error.path,
            source: error.source,
        }),
    }
}

/// Writes `bytes` to the file at `path` as [`replace_file`] does, with the
/// permission bits `mode` whatever the umask is. The temporary file has at
/// most these bits from its creation, so at no moment can more people read
/// `bytes` than can at the end.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] when a step of the write fails. `path` is
/// then unchanged.
pub(crate) fn replace_file_as(path: &Path, bytes: &[u8], mode: u32) -> Result<(), Error> {
    write_file_with(path, mode, |file| {
        file.write_all(bytes).map_err(|source| Error::Unwritable {
            path: path.to_path_buf(),
            source,
        })
    })
}

/// Writes `bytes` to a new temporary file beside `target`, syncs it and
/// returns its path, for [`Store::create`], which links it to `target` only
/// when no record is there. The name starts with `.`, so [`Store::list`]
/// skips it.
///
/// [`Store::create`]: super::Store::create
/// [`Store::list`]: super::Store::list
pub(super) fn write_temp(target: &Path, bytes: &[u8]) -> Result<PathBuf, Error> {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let unwritable = |source| Error::Unwritable {
        path: temp.clone(),
        source,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let opened = OpenOptions::new().write(true).create_new(true).open(&temp);
    let mut file = opened.map_err(unwritable)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(unwritable(error));
    }
    Ok(temp)
}

/// Copies the file at `from` to `to` in one step, with the permission bits
/// `mode`: it streams the bytes to a temporary file beside `to`, syncs it,
/// renames it over `to` and syncs the directory (DUR-1). It returns the
/// file's SHA-256 digest in lowercase hex, computed from the bytes it
/// wrote.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when `from` cannot be read, and
/// [`Error::Unwritable`] when a step of the write fails. The temporary file
/// is removed after a failure.
pub(crate) fn copy_file(from: &Path, to: &Path, mode: u32) -> Result<String, Error> {
    let mut source = open(from).map_err(|source| Error::StateUnreadable {
        path: from.to_path_buf(),
        source,
    })?;
    write_from(&mut source, from, to, mode)
}

/// Copies a git index file from `from` to `to` as [`copy_file`] does, and
/// gives the copy the modification time of `from`.
///
/// git reads the content of a file again when the file changed in the same
/// second as the index or later, because its size and times may then look
/// unchanged. The time is read before the content, so an index that git
/// replaces meanwhile only makes git read more files again.
///
/// # Errors
///
/// Returns the errors of [`copy_file`], [`Error::StateUnreadable`] when the
/// time of `from` cannot be read, and [`Error::Unwritable`] when the time of
/// `to` cannot be set. The copy is removed after such a failure.
pub(crate) fn copy_index(from: &Path, to: &Path) -> Result<(), Error> {
    let time = fs::metadata(from)
        .and_then(|found| found.modified())
        .map_err(|source| Error::StateUnreadable {
            path: from.to_path_buf(),
            source,
        })?;
    copy_file(from, to, 0o600)?;
    let dated = open(to).and_then(|copy| copy.set_modified(time));
    dated.map_err(|source| {
        let _ = fs::remove_file(to);
        Error::Unwritable {
            path: to.to_path_buf(),
            source,
        }
    })
}

/// Writes the bytes that `source` reads to `to` in one step, with the
/// permission bits `mode`, as [`copy_file`] does, and returns their SHA-256
/// digest in lowercase hex. `from` names the source in an error.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] with `from` when `source` fails, and
/// [`Error::Unwritable`] when a step of the write fails. The temporary file
/// is removed after a failure.
pub(crate) fn write_from(
    source: &mut impl io::Read,
    from: &Path,
    to: &Path,
    mode: u32,
) -> Result<String, Error> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let unreadable = |source| Error::StateUnreadable {
        path: from.to_path_buf(),
        source,
    };
    let name = to
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let unwritable = |source| Error::Unwritable {
        path: temp.clone(),
        source,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let opened = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temp);
    let mut file = opened.map_err(unwritable)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    let copied: Result<(), Error> = loop {
        let count = match source.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(count) => count,
            Err(error) => break Err(unreadable(error)),
        };
        let chunk = buffer.get(..count).unwrap_or_default();
        hasher.update(chunk);
        if let Err(error) = file.write_all(chunk) {
            break Err(unwritable(error));
        }
    };
    let synced = copied.and_then(|()| {
        // The umask may have narrowed `mode` when the file was created.
        file.set_permissions(fs::Permissions::from_mode(mode))
            .and_then(|()| file.sync_all())
            .map_err(unwritable)
    });
    if let Err(error) = synced {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let renamed = fs::rename(&temp, to);
    if let Err(source) = renamed {
        let _ = fs::remove_file(&temp);
        return Err(Error::Unwritable {
            path: to.to_path_buf(),
            source,
        });
    }
    if let Some(dir) = to.parent() {
        sync_dir(dir);
    }
    Ok(hex_digest(&hasher.finalize()))
}

/// Writes a new file at `to` in one step, with the permission bits `mode`:
/// `fill` writes the bytes into a temporary file `.<name>.<pid>.tmp` beside
/// `to`, which is synced and renamed over `to`, and then the directory is
/// synced (DUR-1). It first removes each temporary file of `to` that an
/// earlier run left when it stopped partway, whatever its process id.
///
/// # Errors
///
/// Returns the failure of `fill`, and [`Error::Unwritable`] when a step of
/// the write fails. The temporary file is removed after a failure.
pub(crate) fn write_file_with(
    to: &Path,
    mode: u32,
    fill: impl FnOnce(&mut File) -> Result<(), Error>,
) -> Result<(), Error> {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let name = to
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = to.parent().unwrap_or_else(|| Path::new("."));
    remove_stale_temps(dir, &name)?;
    let temp = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let unwritable = |source| Error::Unwritable {
        path: temp.clone(),
        source,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let opened = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temp);
    let mut file = opened.map_err(unwritable)?;
    let written = fill(&mut file).and_then(|()| {
        // The umask may have narrowed `mode` when the file was created.
        file.set_permissions(fs::Permissions::from_mode(mode))
            .and_then(|()| file.sync_all())
            .map_err(unwritable)
    });
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/store/replace.rs is the module that writes durable files (DUR-1)"
    )]
    let renamed = fs::rename(&temp, to);
    if let Err(source) = renamed {
        let _ = fs::remove_file(&temp);
        return Err(Error::Unwritable {
            path: to.to_path_buf(),
            source,
        });
    }
    sync_dir(dir);
    Ok(())
}

/// Returns each `<name>` whose write could have left the temporary file
/// `found`: `.<name>.<pid>.<n>.tmp`, which [`replace_file`] leaves through
/// crumbkit-durable, and `.<name>.<pid>.tmp`, which the other writes here
/// and earlier versions of mxv leave. A name such as `.a.1.2.tmp` fits
/// both, as `a` and as `a.1`, so a caller checks each. It returns nothing
/// for a name of another form.
pub(crate) fn temp_of(found: &str) -> impl Iterator<Item = &str> {
    /// Returns what comes before the last `.` of `text` when what follows it
    /// is a number.
    fn before_number(text: &str) -> Option<&str> {
        let (before, number) = text.rsplit_once('.')?;
        (!before.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .then_some(before)
    }
    let stem = found
        .strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(".tmp"));
    let old = stem.and_then(before_number);
    let crumbkit = old.and_then(before_number);
    crumbkit.into_iter().chain(old)
}

/// Removes each temporary file of the file `<name>` in `dir`, in either
/// form that [`temp_of`] reads: `.<name>.<pid>.tmp` and crumbkit-durable's
/// `.<name>.<pid>.<n>.tmp`.
fn remove_stale_temps(dir: &Path, name: &str) -> Result<(), Error> {
    let entries = match read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: dir.to_path_buf(),
                source,
            });
        }
    };
    for entry in entries.flatten() {
        let found = entry.file_name();
        let Some(found) = found.to_str() else {
            continue;
        };
        if temp_of(found).any(|target| target == name) {
            let path = entry.path();
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(Error::Unwritable { path, source }),
            }
        }
    }
    Ok(())
}
