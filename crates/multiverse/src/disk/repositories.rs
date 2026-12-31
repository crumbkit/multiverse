//! Finding the repositories inside folders of a checkout, by file descriptor
//! from the checkout's root, as the `tree` module describes.

use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, openat, statat};
use rustix::io::Errno;

use super::tree::{MOST_DEPTH, directory_flags};
use crate::backend::Unread;
use crate::store;

/// The most unreadable folders that a search names. One is enough to stop a
/// removal, so the search names no more.
const MOST_UNREAD: usize = 10;

/// A repository that a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundRepository {
    /// Its folder, relative to the checkout.
    pub(crate) folder: PathBuf,
    /// Its `.git` entry, or its folder when it is a bare repository, relative
    /// to the checkout.
    pub(crate) git: PathBuf,
}

/// What a search found.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Each repository, a repository before those inside it.
    pub(crate) repositories: Vec<FoundRepository>,
    /// Each folder that mxv could not search.
    pub(crate) unread: BTreeSet<Unread>,
}

/// Returns each path below `root` that `relative` can stand for. git's
/// listings hold U+FFFD in place of each byte of a name that is not UTF-8, so
/// such a name stands for each entry that reads the same. The path itself need
/// not exist when every name of it is plain.
pub(crate) fn on_disk(root: &Path, relative: &str) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for name in relative.split('/').filter(|name| !name.is_empty()) {
        if !name.contains(char::REPLACEMENT_CHARACTER) {
            for path in &mut found {
                path.push(name);
            }
            continue;
        }
        let alike = |parent: &PathBuf| -> Vec<PathBuf> {
            let entries = store::read_dir(root.join(parent)).into_iter().flatten();
            entries
                .flatten()
                .map(|entry| entry.file_name())
                .filter(|entry| entry.to_string_lossy() == name)
                .map(|entry| parent.join(entry))
                .collect()
        };
        found = found.iter().flat_map(alike).collect();
    }
    found
}

/// Returns each repository in `folders` of the checkout at `root`, at any
/// depth, without those in a folder of `skip`: a folder that holds an entry
/// named `.git` in any case, or `HEAD`, `objects/` and `refs/` as a bare
/// repository does, whose `HEAD` can be a symbolic link. It follows no symbolic link, looks into no git directory
/// and reads no file. A folder that is gone holds nothing.
pub(crate) fn repositories(
    root: &Path,
    folders: &BTreeSet<String>,
    skip: &BTreeSet<String>,
) -> Found {
    let mut search = Search {
        skip: skip.iter().flat_map(|path| on_disk(root, path)).collect(),
        entered: HashSet::new(),
        found: Found::default(),
    };
    for folder in folders {
        let places = on_disk(root, folder);
        if places.is_empty() {
            search.unread(Unread::Folder(folder.clone()));
        }
        for place in places {
            search.start(root, &place);
        }
    }
    search.found
}

/// One search.
struct Search {
    /// The folders that the search leaves out, relative to the checkout.
    skip: HashSet<PathBuf>,
    /// The folders that the search entered, which it searches once.
    entered: HashSet<PathBuf>,
    /// What it found.
    found: Found,
}

impl Search {
    /// Adds `unread`, unless enough stand there already.
    fn unread(&mut self, unread: Unread) {
        if self.found.unread.len() < MOST_UNREAD {
            self.found.unread.insert(unread);
        }
    }

    /// Searches `folder` of the checkout at `root`.
    fn start(&mut self, root: &Path, folder: &Path) {
        let mut opened = openat(CWD, root, directory_flags(), Mode::empty());
        for name in folder {
            opened = opened.and_then(|fd| openat(&fd, name, directory_flags(), Mode::empty()));
        }
        match opened {
            Ok(fd) => self.directory(&fd, folder, 0),
            // A link is no folder of the checkout, and what it names stays.
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => {}
            Err(_) => self.unread(Unread::Folder(shown(folder))),
        }
    }

    /// Searches the open directory `fd`, which is `path` in the checkout,
    /// `depth` folders below the one where the search began.
    fn directory(&mut self, fd: &OwnedFd, path: &Path, depth: usize) {
        if !self.entered.insert(path.to_path_buf()) {
            return;
        }
        if depth > MOST_DEPTH {
            self.unread(Unread::FolderDepth(shown(path)));
            return;
        }
        let Ok(entries) = entries(fd) else {
            self.unread(Unread::Folder(shown(path)));
            return;
        };
        let has = |name: &str, kind| entries.iter().any(|(at, is)| at == name && *is == kind);
        let bare = (has("HEAD", FileType::RegularFile) || has("HEAD", FileType::Symlink))
            && has("objects", FileType::Directory)
            && has("refs", FileType::Directory);
        let mut add = |git: PathBuf| {
            let folder = path.to_path_buf();
            let repository = FoundRepository { folder, git };
            self.found.repositories.push(repository);
        };
        if bare {
            add(path.to_path_buf());
        }
        for (name, _) in &entries {
            if name.eq_ignore_ascii_case(".git") {
                add(path.join(name));
            }
        }
        for (name, kind) in &entries {
            let child = path.join(name);
            // A git directory is read by git. A bare one still holds what a
            // person put beside git's own entries.
            let of_git = name.eq_ignore_ascii_case(".git")
                || bare && (name == "objects" || name == "refs" || name == "hooks");
            if *kind != FileType::Directory || of_git || self.skip.contains(&child) {
                continue;
            }
            match openat(fd, name, directory_flags(), Mode::empty()) {
                Ok(inner) => self.directory(&inner, &child, depth + 1),
                Err(Errno::NOENT) => {}
                Err(_) => self.unread(Unread::Folder(shown(&child))),
            }
        }
    }
}

/// Returns `path` as text.
fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Returns the name and the kind of each entry of the open directory `fd`,
/// without `.` and `..`. It asks for the kind of an entry only where the
/// listing leaves it out.
fn entries(fd: &OwnedFd) -> Result<Vec<(OsString, FileType)>, Errno> {
    let mut entries = Vec::new();
    for entry in Dir::read_from(fd)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes()).to_os_string();
        if name == "." || name == ".." {
            continue;
        }
        let mut kind = entry.file_type();
        if kind == FileType::Unknown {
            let stat = statat(fd, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            kind = FileType::from_raw_mode(stat.st_mode);
        }
        entries.push((name, kind));
    }
    Ok(entries)
}
