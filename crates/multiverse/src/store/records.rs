//! The store of workspace records: its directory, and the creation, the
//! changes and the deletion of a record.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::replace::write_temp;
use super::{replace_file, sync_dir};
use crate::archive::{ArchiveId, MintHeld, mint_held};
use crate::error::Error;
use crate::host::{Host, ManifestNames};
use crate::name::WorkspaceName;
use crate::record::{Workspace, WorkspaceState};

/// The extension of a record file.
pub(super) const EXTENSION: &str = "json";

/// The directory of workspace records.
#[derive(Clone, Debug)]
pub struct Store {
    /// The directory that holds one `<name>.json` for each workspace.
    pub(super) dir: PathBuf,
    /// The names of the host whose manifest files the records it reads
    /// name.
    pub(super) names: ManifestNames,
}

/// The outcome of [`Store::create`].
#[derive(Debug, PartialEq, Eq)]
pub enum Created {
    /// The store wrote the record.
    Written,
    /// A record with the workspace's name already exists, so the store left
    /// it unchanged.
    Taken,
}

impl Store {
    /// Returns the store whose records live in `dir`, such as
    /// `~/.local/state/mxv/workspaces`. The store creates `dir` on its
    /// first write.
    #[must_use]
    pub const fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            names: ManifestNames::MXV,
        }
    }

    /// Returns the store with `host`'s names, which every record it reads
    /// carries, so a record's manifest methods, such as
    /// [`Workspace::manifest`], read `host`'s manifest file, refuse the
    /// unit names that `host` keeps, and refuse `hosts` entries below
    /// `host`'s proxy domain. A record's stored form does not change.
    /// Without it the records carry mxv's names.
    #[must_use]
    pub fn with_host(mut self, host: &Host) -> Self {
        self.names = host.manifest_names();
        self
    }

    /// Returns the directory of the records.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the path of the record of `name`.
    #[must_use]
    pub fn path(&self, name: &WorkspaceName) -> PathBuf {
        self.dir.join(format!("{name}.{EXTENSION}"))
    }

    /// Writes the record of `workspace` unless the store already holds a
    /// record with its name. Two runs that create the same name at once
    /// write one record, and the other run reads [`Created::Taken`]. A
    /// workspace without a stable id gets one first, so every record that
    /// the store creates holds one. A workspace with a checkout that does
    /// not match its kind is refused before anything changes, in memory or
    /// on disk.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MismatchedCheckout`] when a checkout does not match
    /// the workspace's kind, [`Error::Unwritable`] when the directory or the
    /// record cannot be written, and the errors of [`Workspace::ensure_id`].
    pub fn create(&self, workspace: &mut Workspace) -> Result<Created, Error> {
        workspace.check_checkouts()?;
        workspace.ensure_id()?;
        let target = self.path(&workspace.name);
        let bytes = record_bytes(workspace, &target)?;
        let unwritable = |source| Error::Unwritable {
            path: target.clone(),
            source,
        };
        fs::create_dir_all(&self.dir).map_err(unwritable)?;
        let temp = write_temp(&target, &bytes)?;
        // A hard link fails when the target exists, so it creates the
        // record in one step without replacing another run's record.
        // write_atomically replaces a record that exists, so it cannot.
        #[expect(
            clippy::disallowed_methods,
            reason = "crates/multiverse/src/store/records.rs creates a record only when none exists, which a hard link does in one step (KIT-DUR-1)"
        )]
        let linked = fs::hard_link(&temp, &target);
        let _ = fs::remove_file(&temp);
        match linked {
            Ok(()) => {
                sync_dir(&self.dir);
                Ok(Created::Written)
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Created::Taken),
            Err(error) => Err(unwritable(error)),
        }
    }

    /// Writes the record of `workspace` over the record with its name, and
    /// writes nothing when no record of the name exists, because only
    /// [`Store::create`] makes a record. A command that read the record
    /// before another command archived or removed the workspace therefore
    /// cannot write it back. It never changes the workspace's state, which
    /// only [`Store::advance`] does, and writes nothing when the record on
    /// disk holds another state than `workspace`, such as when `mxv new`
    /// finished the workspace after this command read it. A workspace whose
    /// record an earlier version wrote, which has no stable id, gets one
    /// first, so the record on disk holds the id before any docker object
    /// is labelled with it. The exception is a record without an id beside
    /// an archive record of its name that an older mxv left retiring
    /// without a workspace id, or that cannot be read: the update mints no
    /// id, so the archive and the record still read as one workspace, and
    /// it raises the version only as far as the record's checkouts need. A
    /// workspace with a checkout that does not match its kind is refused
    /// before anything changes, in memory or on disk.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MismatchedCheckout`] when a checkout does not match
    /// the workspace's kind, [`Error::RecordMissing`] when no record of the
    /// name exists, [`Error::StateChanged`] when the record on disk holds
    /// another state, the errors of [`Store::read`] when the record on disk
    /// cannot be read, [`Error::Unwritable`] when the record cannot be
    /// written, and the errors of [`Workspace::ensure_id`].
    pub fn update(&self, workspace: &mut Workspace) -> Result<(), Error> {
        workspace.check_checkouts()?;
        self.check_stored(workspace)?;
        if workspace.id.is_none() && self.mint_held(&workspace.name).is_some() {
            workspace.raise_version();
            let target = self.path(&workspace.name);
            let bytes = record_bytes(workspace, &target)?;
            return replace_file(&target, &bytes);
        }
        self.write(workspace)
    }

    /// Returns why an update of the record of `name` must not mint a stable
    /// id, or `None` when it may. The archives lie in `archives`, beside
    /// the store's directory.
    pub(crate) fn mint_held(&self, name: &WorkspaceName) -> Option<MintHeld> {
        let archives = self.dir.parent()?.join("archives");
        mint_held(&archives, name)
    }

    /// Moves the workspace to the state `to` and writes its record. It
    /// makes two moves: from [`WorkspaceState::Creating`] to
    /// [`WorkspaceState::Live`], which `mxv new` makes with its last write,
    /// and from [`WorkspaceState::Live`] to [`WorkspaceState::Retiring`],
    /// which `mxv archive` makes before it writes the archive record. A
    /// move from retiring into an archive to retiring into the same
    /// archive writes nothing, so a resumed archive may make it again.
    /// Like [`Store::update`], it writes nothing when no record of the name
    /// exists or the record on disk holds another state than `workspace`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransitionRefused`] for any other move, and the
    /// errors of [`Store::update`]. `workspace` keeps its state after a
    /// failure.
    pub fn advance(&self, workspace: &mut Workspace, to: WorkspaceState) -> Result<(), Error> {
        let from = workspace.state();
        match (&from, &to) {
            (WorkspaceState::Creating, WorkspaceState::Live)
            | (WorkspaceState::Live, WorkspaceState::Retiring { .. }) => {}
            (WorkspaceState::Retiring { archive: held }, WorkspaceState::Retiring { archive })
                if held == archive =>
            {
                return self.check_stored(workspace);
            }
            _ => {
                return Err(Error::TransitionRefused {
                    name: workspace.name.clone(),
                    from,
                    to,
                });
            }
        }
        self.move_to(workspace, to)
    }

    /// Moves a retiring workspace to retiring into the archive `archive`,
    /// for `mxv archive` when the archive record that an earlier run wrote
    /// carries another id than the workspace's state names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransitionRefused`] when the workspace is not
    /// retiring, and the errors of [`Store::update`]. `workspace` keeps its
    /// state after a failure.
    pub fn repoint(&self, workspace: &mut Workspace, archive: &ArchiveId) -> Result<(), Error> {
        let to = WorkspaceState::retiring(archive.clone());
        let from = workspace.state();
        if from.archive().is_none() {
            return Err(Error::TransitionRefused {
                name: workspace.name.clone(),
                from,
                to,
            });
        }
        self.move_to(workspace, to)
    }

    /// Moves a retiring workspace back to live, for an archive that is
    /// abandoned before it deleted any checkout. The caller deletes the
    /// archive record first, so a failure here leaves a retiring workspace
    /// without an archive record, which the next repair moves again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransitionRefused`] when the workspace is not
    /// retiring, and the errors of [`Store::update`]. `workspace` keeps its
    /// state after a failure.
    pub fn abandon(&self, workspace: &mut Workspace) -> Result<(), Error> {
        let from = workspace.state();
        if from.archive().is_none() {
            return Err(Error::TransitionRefused {
                name: workspace.name.clone(),
                from,
                to: WorkspaceState::Live,
            });
        }
        self.move_to(workspace, WorkspaceState::Live)
    }

    /// Writes the record of `workspace` in the state `to`, once its
    /// checkouts match its kind and the record on disk holds the state that
    /// `workspace` holds.
    fn move_to(&self, workspace: &mut Workspace, to: WorkspaceState) -> Result<(), Error> {
        workspace.check_checkouts()?;
        self.check_stored(workspace)?;
        let from = workspace.state();
        workspace.set_state(to);
        let written = self.write(workspace);
        if written.is_err() {
            workspace.set_state(from);
        }
        written
    }

    /// Returns an error unless the store holds a record of `workspace`'s
    /// name in the state that `workspace` holds.
    fn check_stored(&self, workspace: &Workspace) -> Result<(), Error> {
        // The check and the rename in `replace_file` are two steps. A
        // caller that holds the workspace's lock is safe, because an
        // archive deletes the record under that lock. `mxv new` and
        // `mxv remove` write and delete the record without the lock, so a
        // record that one of them changes between the check and the rename
        // is still overwritten. Making them take the workspace's lock
        // closes this window.
        match self.read(&workspace.name)? {
            None => Err(Error::RecordMissing {
                name: workspace.name.clone(),
            }),
            Some(stored) if stored.state() != workspace.state() => Err(Error::StateChanged {
                name: workspace.name.clone(),
            }),
            Some(_) => Ok(()),
        }
    }

    /// Writes the record of `workspace` over the record with its name.
    fn write(&self, workspace: &mut Workspace) -> Result<(), Error> {
        let target = self.path(&workspace.name);
        workspace.ensure_id()?;
        let bytes = record_bytes(workspace, &target)?;
        replace_file(&target, &bytes)
    }

    /// Deletes the record of `name`. Deleting a record that does not exist
    /// succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the record cannot be deleted.
    pub fn delete(&self, name: &WorkspaceName) -> Result<(), Error> {
        let path = self.path(name);
        match fs::remove_file(&path) {
            Ok(()) => {
                sync_dir(&self.dir);
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(Error::Unwritable { path, source }),
        }
    }
}

/// Returns the JSON of `workspace`, ending with a line feed.
fn record_bytes(workspace: &Workspace, target: &Path) -> Result<Vec<u8>, Error> {
    let mut bytes =
        serde_json::to_vec_pretty(workspace).map_err(|source| Error::CorruptRecord {
            path: target.to_path_buf(),
            source,
        })?;
    bytes.push(b'\n');
    Ok(bytes)
}
