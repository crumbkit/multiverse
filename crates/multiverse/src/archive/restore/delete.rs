//! Deleting an archive that nobody wants back, or giving up one that did not
//! finish.

use crate::archive::{Archive, ArchiveState, ArchivedRemoval, Archives, StoppedRestore};
use crate::backend::Backend;
use crate::error::Error;
use crate::health;
use crate::printable::{in_quotes, path_in_quotes};
use crate::workspaces::{Mode, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Deletes every pin of `archive`, those that its record names and any
    /// other below each checkout's pin directory, and returns why one could
    /// not be deleted, for each one.
    pub(super) fn delete_pins(&self, archive: &Archive) -> Vec<String> {
        let mut warnings = Vec::new();
        for checkout in &archive.checkouts {
            let repository = checkout.pin_repository();
            if !repository.is_dir() {
                continue;
            }
            let holder = checkout.pin_holder();
            let dir = checkout.pin_dir();
            let mut pins: Vec<String> = checkout.pins().into_iter().map(|(pin, _)| pin).collect();
            match self.backend.refs_under(holder, dir) {
                Ok(found) => {
                    for (rest, _) in found {
                        let pin = format!("{dir}{rest}");
                        if !pins.contains(&pin) {
                            pins.push(pin);
                        }
                    }
                }
                Err(error) => warnings.push(format!(
                    "mxv could not list the pins below {dir} in {}: {error}",
                    path_in_quotes(repository),
                    dir = in_quotes(&dir)
                )),
            }
            for pin in pins {
                if let Err(error) = self.backend.delete_ref(holder, &pin) {
                    warnings.push(format!(
                        "mxv could not delete the pin {pin} in {}: {error}",
                        path_in_quotes(repository),
                        pin = in_quotes(&pin)
                    ));
                }
            }
        }
        warnings
    }

    /// Deletes the archive `name` and its pins, and returns what it deleted,
    /// or `None` when no archive has the name. The caller reports an archive
    /// that has not finished.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns [`Error::Unwritable`] when the archive cannot be deleted, and,
    /// before it deletes anything, when the move of the archive to a dated
    /// name stopped, because the other record names the same pins and tar.
    pub fn remove_archive(
        &self,
        archives: &Archives,
        archive: Archive,
        mode: Mode,
    ) -> Result<ArchivedRemoval, Error> {
        self.same_host(archives)?;
        if let Some(other) = archives.other_half(&archive)? {
            return Err(Error::Unwritable {
                path: archives.dir_of(&archive.name),
                source: std::io::Error::other(format!(
                    "the move of the archive stopped, and the record {} holds it too, so `mxv repair {}` finishes the move first",
                    other.name, archive.name
                )),
            });
        }
        if mode == Mode::DryRun {
            return Ok(ArchivedRemoval {
                archive,
                warnings: Vec::new(),
                services: None,
                secrets: 0,
                stopped: StoppedRestore::default(),
            });
        }
        let warnings = self.delete_pins(&archive);
        (self.checkpoint)("unpinned")?;
        archives.delete(&archive)?;
        Ok(ArchivedRemoval {
            archive,
            warnings,
            services: None,
            secrets: 0,
            stopped: StoppedRestore::default(),
        })
    }

    /// Abandons `archive`, an archive that stopped before it deleted any
    /// checkout: it deletes the archive's pins, its private tar and its
    /// record with [`Workspaces::remove_archive`], and then moves the
    /// workspace record back to live with [`Store::abandon`](crate::Store::abandon).
    /// The record goes before the state moves, so a run that stops between
    /// them leaves a retiring workspace with no archive record, which
    /// [`Workspaces::repair`] moves to live. It returns `None` and changes
    /// nothing unless `archive` is [`ArchiveState::Retiring`], the
    /// workspace of its name is the one it archives, and that workspace is
    /// untouched (`health::untouched`). A workspace record without a state,
    /// as an older mxv wrote it, reads as live, so its state does not move.
    /// In [`Mode::DryRun`] it deletes nothing. The caller holds the
    /// workspace's lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the errors of reading the workspace record, of
    /// [`Workspaces::remove_archive`] and of [`Store::abandon`](crate::Store::abandon).
    pub fn abandon_archive(
        &self,
        archives: &Archives,
        archive: Archive,
        mode: Mode,
    ) -> Result<Option<ArchivedRemoval>, Error> {
        self.same_host(archives)?;
        let Some(mut workspace) = self.store.read(&archive.name)? else {
            return Ok(None);
        };
        if archive.state != ArchiveState::Retiring
            || !health::same_workspace(&archive, &workspace)
            || !health::untouched(&workspace, &self.host)
        {
            return Ok(None);
        }
        let removal = self.remove_archive(archives, archive, mode)?;
        if mode == Mode::DryRun {
            return Ok(Some(removal));
        }
        (self.checkpoint)("unrecorded")?;
        if workspace.state().archive().is_some() {
            self.store.abandon(&mut workspace)?;
        }
        (self.checkpoint)("abandoned")?;
        Ok(Some(removal))
    }
}
