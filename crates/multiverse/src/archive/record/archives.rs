//! The directory of archives: reading, writing, renaming and deleting them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::foreign::foreign_reference;
use super::read::read_record;
use super::{Archive, ArchiveId};
use crate::archive::ignored::IGNORED_TAR;
use crate::archive::{ArchiveHook, Hook, RECORD_FILE, WIP_INDEX};
use crate::error::Error;
use crate::health::rename_pair;
use crate::host::Host;
use crate::name::WorkspaceName;
use crate::store::{self, MOST_RECORD_BYTES};
use crate::workspaces::delete_directory;

/// The archives that one state directory holds, with the data directory
/// that holds what their records only name.
#[derive(Clone, Debug)]
pub struct Archives {
    /// The directory that holds one directory for each archive, by name.
    dir: PathBuf,
    /// The directory that holds each archive's private tar of ignored
    /// files, in a directory named by the archive's id.
    data: PathBuf,
    /// The host whose references, suffixes and commits the archives write.
    host: Host,
    /// The hook that keeps the host's own files of a workspace, or `None`.
    hook: Option<Hook>,
}

/// The archives that [`Archives::list`] found.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct ArchiveRecords {
    /// Each archive that could be read, in name order.
    pub archives: Vec<Archive>,
    /// The error of each record that could not be read, in name order.
    pub problems: Vec<Error>,
}

impl Archives {
    /// Returns the archives in `dir`, such as
    /// `~/.local/state/mxv/archives`, whose tars of ignored files lie in
    /// `data`, such as `~/.local/share/mxv/archives`.
    #[must_use]
    pub const fn new(dir: PathBuf, data: PathBuf) -> Self {
        Self {
            dir,
            data,
            host: Host::mxv(),
            hook: None,
        }
    }

    /// Returns the archives with `hook`, which writes the host's own files
    /// of a workspace into each archive and checks them after each
    /// restore, as [`ArchiveHook`] says. Without a hook, a restore refuses
    /// an archive that holds a host's files with
    /// [`RestoreRefusal::HostHookMissing`](crate::RestoreRefusal::HostHookMissing).
    #[must_use]
    pub fn with_archive_hook(mut self, hook: Box<dyn ArchiveHook>) -> Self {
        self.hook = Some(Hook(hook.into()));
        self
    }

    /// Returns the error of the record `archive` at `path` when another
    /// host owned its workspace, as [`Error::OtherHost`], or wrote its
    /// references, or `None` when it is this host's.
    fn foreign(&self, archive: &Archive, path: &Path) -> Option<Error> {
        match archive.owner() {
            Some(owner) if owner != self.host.name() => Some(Error::OtherHost {
                workspace: archive.name.clone(),
                owner: owner.clone(),
            }),
            _ => foreign_reference(archive, &self.host, path),
        }
    }

    /// Returns the hook, or `None`.
    pub(crate) const fn hook(&self) -> Option<&Hook> {
        self.hook.as_ref()
    }

    /// Returns the archives with `host`'s names: its pins below
    /// `refs/<host>/archives/`, its kept references below
    /// `refs/<host>/kept/`, its quarantine suffix, its commit of
    /// uncommitted work, its manifest file and its `AGENTS.md` text. They
    /// read only the records whose references lie in `host`'s namespaces,
    /// and refuse another host's record as corrupt. Without it they use
    /// [`Host::mxv`].
    #[must_use]
    pub fn with_host(mut self, host: Host) -> Self {
        self.host = host;
        self
    }

    /// Returns the host whose names the archives write.
    pub(crate) const fn host(&self) -> &Host {
        &self.host
    }

    /// Returns the directory of the archive of `name`.
    #[must_use]
    pub fn dir_of(&self, name: &WorkspaceName) -> PathBuf {
        self.dir.join(name.as_str())
    }

    /// Returns the data directory of the archive `id`, which holds its
    /// private tar of ignored files.
    #[must_use]
    pub fn data_of(&self, id: &ArchiveId) -> PathBuf {
        self.data.join(id.as_str())
    }

    /// Returns the record of the archive of `name`, or `None` when no
    /// archive has the name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the record cannot be read,
    /// [`Error::NewerRecord`] when a newer multiverse wrote it,
    /// [`Error::CorruptRecord`] when it is not a record,
    /// [`Error::MismatchedRecord`] when it holds another name, and
    /// [`Error::OtherHost`] when another host profile owned the workspace.
    pub fn read(&self, name: &WorkspaceName) -> Result<Option<Archive>, Error> {
        let path = self.dir_of(name).join(RECORD_FILE);
        let found = read_record(&path)?;
        match found {
            Some(archive) if archive.name != *name => Err(Error::MismatchedRecord {
                path,
                name: archive.name.to_string(),
            }),
            Some(archive) => match self.foreign(&archive, &path) {
                Some(error) => Err(error),
                None => Ok(Some(archive)),
            },
            None => Ok(None),
        }
    }

    /// Returns every archive in name order, and the error of each record
    /// that cannot be read, so one bad record does not hide the others.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the directory cannot be read.
    pub fn list(&self) -> Result<ArchiveRecords, Error> {
        let unreadable = |source| Error::StateUnreadable {
            path: self.dir.clone(),
            source,
        };
        let mut records = ArchiveRecords {
            archives: Vec::new(),
            problems: Vec::new(),
        };
        let entries = match store::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(records),
            Err(error) => return Err(unreadable(error)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(unreadable)?;
            // A name never starts with `.`, so such a directory is one that
            // a repair moved aside, which no listing shows.
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            paths.push(entry.path().join(RECORD_FILE));
        }
        paths.sort();
        for path in paths {
            match read_record(&path) {
                Ok(Some(archive)) => match self.foreign(&archive, &path) {
                    Some(error) => records.problems.push(error),
                    None => records.archives.push(archive),
                },
                Ok(None) => {}
                Err(error) => records.problems.push(error),
            }
        }
        Ok(records)
    }

    /// Writes the record of `archive`, and syncs it and its directory before
    /// it returns. The archive's directory is private to the person. This is
    /// the one place that raises an archive's version to
    /// [`HOST_ARCHIVE_VERSION`](crate::HOST_ARCHIVE_VERSION) when it holds a host's data or files, so the
    /// record in memory and on disk name the same version.
    pub(in crate::archive) fn write(&self, archive: &mut Archive) -> Result<(), Error> {
        archive.raise_version();
        let dir = self.dir_of(&archive.name);
        store::private_dir(&dir)?;
        let target = dir.join(RECORD_FILE);
        let mut bytes =
            serde_json::to_vec_pretty(archive).map_err(|source| Error::CorruptRecord {
                path: target.clone(),
                source,
            })?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MOST_RECORD_BYTES {
            return Err(Error::Unwritable {
                path: target,
                source: io::ErrorKind::FileTooLarge.into(),
            });
        }
        store::replace_file(&target, &bytes)
    }

    /// Returns the path of the temporary index in the directory of the
    /// archive of `name`, through which the archive reads and commits a
    /// checkout's uncommitted work, and makes the directory when it is
    /// missing. The directory is private to the person.
    pub(in crate::archive) fn wip_index(&self, name: &WorkspaceName) -> Result<PathBuf, Error> {
        let dir = self.dir_of(name);
        store::private_dir(&dir)?;
        Ok(dir.join(WIP_INDEX))
    }

    /// Returns the directory that a repair moves the directory of an
    /// archive whose pins are gone to, as
    /// [`Workspaces::repair`](crate::Workspaces::repair) says: `.<name>.<id>` beside it, which no
    /// listing shows, because a name never starts with `.`.
    #[must_use]
    pub fn aside_of(&self, archive: &Archive) -> PathBuf {
        self.dir.join(format!(".{}.{}", archive.name, archive.id))
    }

    /// Returns the private tar of the ignored files of `archive`, when it
    /// exists.
    #[must_use]
    pub fn ignored_tar(&self, archive: &Archive) -> Option<PathBuf> {
        let tar = self.data_of(&archive.id).join(IGNORED_TAR);
        tar.exists().then_some(tar)
    }

    /// Moves the directory of `archive`, with its record, its root files
    /// and everything else in it, to [`Archives::aside_of`] in one rename,
    /// so the archive leaves every listing and nothing in it is deleted.
    /// The private tar of its ignored files stays where it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the rename fails, such as when the
    /// target already exists.
    pub(crate) fn move_aside(&self, archive: &Archive) -> Result<PathBuf, Error> {
        let from = self.dir_of(&archive.name);
        let to = self.aside_of(archive);
        store::move_aside(&from, &to)?;
        Ok(to)
    }

    /// Gives `archive` the name `to`, with the workspace's directory and
    /// each checkout's directory moved to the directory of that name
    /// beside the old one, and returns it. The pins and the private tar
    /// are named by the archive's id, so they stay. It writes the renamed
    /// record first, then moves each other entry of the old directory,
    /// such as the copies of the root files and of the workspace manifest,
    /// into the new one with one rename each, then deletes the old
    /// directory. A run that stops partway leaves a record of the same id
    /// under the new name, and the next run moves the entries that are
    /// left. It calls `checkpoint` after the record and after the entries.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when a record, a move or a deletion
    /// fails, and [`Error::StateUnreadable`] when the old directory cannot
    /// be read.
    pub(crate) fn rename(
        &self,
        archive: &Archive,
        to: &WorkspaceName,
        checkpoint: fn(&str) -> Result<(), Error>,
    ) -> Result<Archive, Error> {
        let mut renamed = archive.renamed(to);
        self.write(&mut renamed)?;
        checkpoint("renamed")?;
        let old = self.dir_of(&archive.name);
        let new = self.dir_of(to);
        let unreadable = |source| Error::StateUnreadable {
            path: old.clone(),
            source,
        };
        for entry in store::read_dir(&old).map_err(unreadable)? {
            let name = entry.map_err(unreadable)?.file_name();
            // The record was written new, and the temporary index of the
            // uncommitted work is only read while a checkout retires.
            if name == RECORD_FILE || name == WIP_INDEX || new.join(&name).exists() {
                continue;
            }
            store::move_aside(&old.join(&name), &new.join(&name))?;
        }
        checkpoint("entries moved")?;
        delete_directory(&old)?;
        store::sync_dir(&self.dir);
        Ok(renamed)
    }

    /// Returns the other record of `archive` when its move to a dated name
    /// stopped. Both records name the same pins and the same private tar, so
    /// until [`Workspaces::repair`](crate::Workspaces::repair) finishes the
    /// move, neither archive is restored or deleted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the directory cannot be read.
    pub fn other_half(&self, archive: &Archive) -> Result<Option<Archive>, Error> {
        let all = self.list()?.archives;
        let pair = rename_pair(archive, &all);
        Ok(pair.map(|(old, dated)| if old.name == archive.name { dated } else { old }.clone()))
    }

    /// Deletes the data directory of `archive`, which holds its ignored
    /// files, then the directory of its record, and everything in them.
    pub(in crate::archive) fn delete(&self, archive: &Archive) -> Result<(), Error> {
        delete_directory(&self.data_of(&archive.id))?;
        store::sync_dir(&self.data);
        delete_directory(&self.dir_of(&archive.name))?;
        store::sync_dir(&self.dir);
        Ok(())
    }

    /// Returns what the directory of archives and the data directory hold
    /// besides the records that [`Archives::list`] reads: each directory
    /// that a repair moved aside, each data directory, and each directory
    /// without its own record. It reads the data directory first. An
    /// archive writes its record before its data directory, so a caller
    /// that lists the records after this call sees the record of every data
    /// directory that a running archive made. It writes nothing.
    ///
    /// A hidden directory counts as moved aside only when it holds a record
    /// whose [`Archives::aside_of`] is the directory itself. A hidden
    /// directory without a record, or with another archive's record, and a
    /// directory of a name that holds no record, are unrecorded.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when a directory cannot be read,
    /// and the read error of a hidden directory's record that cannot be
    /// read, because such a record may be the only copy of an archive's
    /// root files.
    pub(crate) fn leftovers(&self) -> Result<Leftovers, Error> {
        let mut found = Leftovers::default();
        for entry in store::entries(&self.data)? {
            if entry.dir {
                found.data.push((entry.name, entry.path));
            }
        }
        for entry in store::entries(&self.dir)? {
            if !entry.dir {
                continue;
            }
            let path = entry.path;
            if !entry.name.starts_with('.') {
                // `Archives::list` reads the record of a name, so only a
                // directory without one is a leftover.
                match fs::symlink_metadata(path.join(RECORD_FILE)) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        found.unrecorded.push(path);
                    }
                    Ok(_) | Err(_) => {}
                }
                continue;
            }
            match read_record(&path.join(RECORD_FILE))? {
                Some(record) if self.aside_of(&record) == path => {
                    found.aside.push((path, record));
                }
                Some(_) | None => found.unrecorded.push(path),
            }
        }
        Ok(found)
    }
}

/// What [`Archives::leftovers`] found.
#[derive(Debug, Default)]
pub(crate) struct Leftovers {
    /// Each directory `.<name>.<id>` that a repair moved aside, with its
    /// record.
    pub(crate) aside: Vec<(PathBuf, Archive)>,
    /// Each data directory, with the archive id that names it.
    pub(crate) data: Vec<(String, PathBuf)>,
    /// Each directory of the archives without its own record, in path
    /// order.
    pub(crate) unrecorded: Vec<PathBuf>,
}
