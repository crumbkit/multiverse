//! Deleting an archive and its mirror pins.

use crate::archive::{Archive, ArchivedRemoval, Archives};
use crate::backend::Backend;
use crate::error::Error;
use crate::printable::{in_quotes, path_in_quotes};
use crate::workspaces::{Mode, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Deletes every pin of `archive`, those that its record names and any
    /// other below each checkout's pin directory, and returns why one could
    /// not be deleted, for each one.
    pub(in crate::archive) fn delete_pins(&self, archive: &Archive) -> Vec<String> {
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

    /// Deletes the archive and its pins, and returns what it deleted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the archive cannot be deleted.
    pub fn remove_archive(
        &self,
        archives: &Archives,
        archive: Archive,
        mode: Mode,
    ) -> Result<ArchivedRemoval, Error> {
        if mode == Mode::DryRun {
            return Ok(ArchivedRemoval {
                archive,
                warnings: Vec::new(),
                services: None,
                secrets: 0,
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
        })
    }
}
