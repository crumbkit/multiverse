//! Reading the private tar of ignored files: checking its entries against
//! the record, and writing them back into the rebuilt checkouts.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::{Hashing, IGNORED_TAR, IgnoredEntry, IgnoredKind, len};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::store;

/// Why a restore cannot write the kept ignored entries back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IgnoredRefusal {
    /// These entries are missing from the tar, differ from their digest, or
    /// name a path outside the workspace's directory.
    Damaged(Vec<String>),
    /// The rebuilt workspace already holds something at these paths, or at
    /// a directory above them, so a restore would write over it or through
    /// a link.
    Taken(Vec<String>),
}

/// What a restore wrote back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IgnoredRestored {
    /// The path of each entry written back.
    pub(crate) written: Vec<String>,
    /// The path of each damaged entry that a forced restore left out.
    pub(crate) lost: Vec<String>,
}

/// Writes each of `kept` from the tar file in `dir` back into the rebuilt
/// checkout that it was kept from, with its permission bits, and makes the
/// directories above it that do not exist. `checkouts` names each rebuilt
/// checkout's folder with its path. An entry's archived path is
/// `<folder>/<path>`, and it is written at the path of the checkout
/// `folder` joined with `<path>`, the place the archive read it from, which
/// for an old workspace whose checkout is the workspace's directory itself
/// is not below `<folder>`. It checks every entry against the tar and the
/// rebuilt checkouts before it writes any. It refuses when a rebuilt
/// checkout already holds a path, and when an entry is damaged or names no
/// checkout, unless `force` is set, in which case it writes the whole
/// entries and names the others as lost.
///
/// # Errors
///
/// Returns [`Error::StateUnreadable`] when the tar cannot be read, and
/// [`Error::Unwritable`] when an entry cannot be written.
pub(crate) fn restore(
    dir: &Path,
    kept: &[IgnoredEntry],
    checkouts: &[(&str, &Path)],
    force: bool,
) -> Result<Result<IgnoredRestored, IgnoredRefusal>, Error> {
    let tar = dir.join(IGNORED_TAR);
    let whole = whole_entries(&tar, kept)?;
    let mut damaged = Vec::new();
    let mut taken = Vec::new();
    let mut ready = Vec::new();
    for entry in kept {
        let Some((checkout, relative)) = resolve(checkouts, &entry.path) else {
            damaged.push(entry.path.clone());
            continue;
        };
        if is_taken(checkout, &relative) {
            taken.push(entry.path.clone());
        } else if whole.contains(&entry.path) {
            ready.push((entry, checkout.join(&relative)));
        } else {
            damaged.push(entry.path.clone());
        }
    }
    if !taken.is_empty() {
        return Ok(Err(IgnoredRefusal::Taken(taken)));
    }
    if !damaged.is_empty() && !force {
        return Ok(Err(IgnoredRefusal::Damaged(damaged)));
    }
    write_back(&tar, &ready)?;
    Ok(Ok(IgnoredRestored {
        written: ready.iter().map(|(entry, _)| entry.path.clone()).collect(),
        lost: damaged,
    }))
}

/// Returns the path of the checkout among `checkouts` that the archived
/// path `archived`, `<folder>/<path>`, names, with `<path>` as a relative
/// path of plain names, or `None` when no checkout has its folder or
/// `<path>` could leave the checkout.
fn resolve<'a>(checkouts: &[(&str, &'a Path)], archived: &str) -> Option<(&'a Path, PathBuf)> {
    checkouts.iter().find_map(|(folder, path)| {
        let below = archived.strip_prefix(folder)?.strip_prefix('/')?;
        safe_relative(below).map(|relative| (*path, relative))
    })
}

/// Calls `visit` with each entry of the tar at `tar` that one of `kept`
/// names, and that entry of `kept`. A missing tar has no entries, and a tar
/// cut short ends at the first entry that cannot be read.
pub(super) fn each_entry(
    tar: &Path,
    kept: &[IgnoredEntry],
    mut visit: impl FnMut(&IgnoredEntry, &mut tar::Entry<'_, File>) -> Result<(), Error>,
) -> Result<(), Error> {
    let file = match store::open(tar) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(Error::StateUnreadable {
                path: tar.to_path_buf(),
                source,
            });
        }
    };
    let mut archive = tar::Archive::new(file);
    let Ok(entries) = archive.entries() else {
        return Ok(());
    };
    for found in entries {
        let Ok(mut found) = found else {
            break;
        };
        let path = found.path_bytes();
        let Some(entry) = kept
            .iter()
            .find(|entry| entry.path.as_bytes() == path.as_ref())
        else {
            continue;
        };
        visit(entry, &mut found)?;
    }
    Ok(())
}

/// Returns the path of each of `kept` whose entry in the tar at `tar` has
/// the recorded kind, size and digest. It streams each file's bytes, so a
/// large file is never held in memory.
pub(super) fn whole_entries(
    tar: &Path,
    kept: &[IgnoredEntry],
) -> Result<std::collections::HashSet<String>, Error> {
    let mut whole = std::collections::HashSet::new();
    each_entry(tar, kept, |entry, found| {
        let is_whole = match (entry.kind, found.header().entry_type()) {
            (IgnoredKind::Link, tar::EntryType::Symlink) => {
                found.link_name().ok().flatten().is_some_and(|target| {
                    let bytes = target.as_os_str().as_bytes();
                    len(bytes) == entry.size
                        && store::hex_digest(&Sha256::digest(bytes)) == entry.digest
                })
            }
            (IgnoredKind::File, tar::EntryType::Regular) => {
                // One byte past the recorded size shows a longer entry
                // without reading all of it.
                let mut reader = Hashing::new((&mut *found).take(entry.size.saturating_add(1)));
                let read = io::copy(&mut reader, &mut io::sink());
                read.is_ok() && reader.count == entry.size && reader.digest() == entry.digest
            }
            _ => false,
        };
        if is_whole {
            whole.insert(entry.path.clone());
        }
        Ok(())
    })?;
    Ok(whole)
}

/// Writes each of `ready`, whose entries in the tar at `tar` are whole, at
/// the path it is paired with.
fn write_back(tar: &Path, ready: &[(&IgnoredEntry, PathBuf)]) -> Result<(), Error> {
    let mut left: Vec<(&str, &Path)> = ready
        .iter()
        .map(|(entry, to)| (entry.path.as_str(), to.as_path()))
        .collect();
    each_entry(tar, kept_of(ready).as_slice(), |entry, found| {
        let Some(at) = left.iter().position(|(path, _)| *path == entry.path) else {
            return Ok(());
        };
        let (_, to) = left.swap_remove(at);
        write_entry(entry, to, found)
    })?;
    if let Some((path, _)) = left.first() {
        // The tar changed between the check and the write.
        return Err(Error::StateUnreadable {
            path: tar.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("the tar no longer holds {path}", path = in_quotes(&path)),
            ),
        });
    }
    Ok(())
}

/// Returns a copy of the entry of each of `ready`.
fn kept_of(ready: &[(&IgnoredEntry, PathBuf)]) -> Vec<IgnoredEntry> {
    ready.iter().map(|(entry, _)| (*entry).clone()).collect()
}

/// Returns `path` as a relative path of plain names, or `None` when it is
/// empty, absolute, or holds `.` or `..`, which could leave the workspace.
fn safe_relative(path: &str) -> Option<PathBuf> {
    let relative = Path::new(path);
    let plain = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    (plain && !path.is_empty() && !path.ends_with('/')).then(|| relative.to_path_buf())
}

/// Reports whether `root` already holds something at `relative`, or holds
/// something other than a directory at a directory above it, such as a
/// file or a symbolic link that a write would follow.
fn is_taken(root: &Path, relative: &Path) -> bool {
    let mut at = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        at.push(component);
        let last = components.peek().is_none();
        match fs::symlink_metadata(&at) {
            Ok(_) if last => return true,
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        }
    }
    false
}

/// Writes the tar's entry `found` at `to` as `entry` records it, with its
/// permission bits.
fn write_entry(
    entry: &IgnoredEntry,
    to: &Path,
    found: &mut tar::Entry<'_, File>,
) -> Result<(), Error> {
    let unwritable = |source| Error::Unwritable {
        path: to.to_path_buf(),
        source,
    };
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(unwritable)?;
    }
    match entry.kind {
        IgnoredKind::File => {
            let digest = store::write_from(&mut found.take(entry.size), to, to, entry.mode)?;
            if digest != entry.digest {
                let _ = fs::remove_file(to);
                return Err(unwritable(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the tar's entry changed between the check and the write",
                )));
            }
        }
        IgnoredKind::Link => {
            let target = found
                .link_name()
                .ok()
                .flatten()
                .ok_or_else(|| unwritable(io::Error::from(io::ErrorKind::InvalidData)))?;
            std::os::unix::fs::symlink(&target, to).map_err(unwritable)?;
        }
    }
    Ok(())
}
