//! Retiring one checkout: pinning what the archive keeps of it, moving it
//! aside, comparing it there, and deleting it or moving it back.

use std::io;
use std::path::Path;

use super::snapshot::{Order, Snapshot};
use crate::archive::admit::{ArchiveRefusal, NotRestored};
use crate::archive::{ArchivedCheckout, Archives, IgnoredEntry, IgnoredSource, ignored};
use crate::backend::{Backend, RefHolder};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};
use crate::store;
use crate::workspaces::{CheckoutRemoval, Entry, Removal, Workspaces, beside, delete_directory};

/// What the plan and the record say about one checkout that an archive
/// retires, which the compare after the move reads.
pub(super) struct Retiring<'a> {
    /// The files whose uncommitted content the archive leaves out.
    pub(super) left_out: &'a [String],
    /// The ignored entries that the plan keeps of the checkout.
    pub(super) sources: &'a [IgnoredSource],
    /// The ignored entries that the record and the tar keep of the checkout.
    pub(super) kept: &'a [IgnoredEntry],
    /// The archives, below whose data the files are compared.
    pub(super) archives: &'a Archives,
    /// What the plan says that a restore would not bring back as it was, or
    /// `None` when it says nothing of the checkout.
    pub(super) not_restored: Option<&'a NotRestored>,
}

impl Retiring<'_> {
    /// Returns one sentence for each ignored entry of the checkout moved to
    /// `held` that differs from what the tar keeps, or is gone.
    fn ignored_differences(&self, held: &Path) -> Result<Vec<String>, Error> {
        let moved = ignored::on_disk(self.sources, held);
        Ok(ignored::changed(self.kept, &moved)?
            .into_iter()
            .map(|path| {
                let relative = path.split_once('/').map_or(path.as_str(), |(_, rest)| rest);
                format!(
                    "the ignored file {} changed after the archive kept it",
                    in_quotes(relative)
                )
            })
            .collect())
    }
}

impl<B: Backend> Workspaces<B> {
    /// Moves back each checkout of `workspace` that an earlier run left
    /// [`beside`] it under the quarantine suffix, so it is read in its
    /// place.
    pub(in crate::archive) fn put_back(&self, workspace: &Workspace) -> Result<(), Error> {
        for checkout in &workspace.checkouts {
            let Some(held) = beside(&checkout.path, crate::workspaces::QUARANTINE_SUFFIX) else {
                continue;
            };
            if Entry::at(&held)? == Entry::Present && Entry::at(&checkout.path)? == Entry::Absent {
                store::move_aside(&held, &checkout.path)?;
            }
        }
        Ok(())
    }

    /// Writes every pin of `archived`, the checkout that `planned` retires,
    /// and deletes a pin below its pin directory that an earlier run wrote
    /// and the record no longer names. The objects of a clone may exist
    /// only in the clone, so they are fetched into the mirror, while the
    /// mirror's lock is held, and the fetch checks what each pin names.
    pub(super) fn pin(
        &self,
        planned: &CheckoutRemoval,
        archived: &ArchivedCheckout,
    ) -> Result<(), Error> {
        let pins = archived.pins();
        let mirror = &archived.mirror;
        let holder = RefHolder::Mirror(mirror);
        let _lock = self.lock_mirror(mirror)?;
        // git matches the directory as a whole component, so this lists the
        // pins below it and a pin of version 1 at the directory itself,
        // which an earlier run of an older multiverse wrote and which would
        // stop git from writing any pin below it.
        let dir = archived.pin_dir();
        for (rest, _) in self.backend.refs_under(holder, dir)? {
            let reference = format!("{dir}{rest}");
            if !pins.iter().any(|(pin, _)| *pin == reference) {
                self.backend.delete_ref(holder, &reference)?;
            }
        }
        self.backend
            .fetch_into_mirror(mirror, &planned.checkout.path, &pins)
    }

    /// Moves the checkout that `planned` describes aside, compares it with
    /// `admitted`, with what `archived` keeps of it and with the ignored
    /// entries that the tar keeps of it, and deletes it. It puts a checkout
    /// that differs back in its place and returns the refusal. Otherwise it
    /// returns each entry that appeared at the top level of a disposable
    /// directory after `admitted` was taken, with the folder in front, such
    /// as `app: target/late.o`, which the deletion deleted. The
    /// uncommitted work is read without `retiring.left_out` through
    /// `index`.
    pub(super) fn retire(
        &self,
        _removal: &Removal,
        planned: &CheckoutRemoval,
        archived: &ArchivedCheckout,
        admitted: &Snapshot,
        retiring: Retiring<'_>,
        index: &Path,
    ) -> Result<Result<Vec<String>, ArchiveRefusal>, Error> {
        let checkout = &planned.checkout;
        let invalid = || Error::Unwritable {
            path: checkout.path.clone(),
            source: io::ErrorKind::InvalidInput.into(),
        };
        let held =
            beside(&checkout.path, crate::workspaces::QUARANTINE_SUFFIX).ok_or_else(invalid)?;
        let doomed = beside(&checkout.path, crate::workspaces::ASIDE_SUFFIX).ok_or_else(invalid)?;
        delete_directory(&doomed)?;
        (self.checkpoint)(&format!("before-move:{}", checkout.name))?;
        store::move_aside(&checkout.path, &held)?;
        (self.checkpoint)(&format!("moved:{}", checkout.name))?;
        let compared = self
            .not_restored(retiring.archives, planned, &held, retiring.left_out)
            .and_then(|now| {
                let moved =
                    self.snapshot(&held, planned, retiring.left_out, index, Order::InTurn)?;
                let mut differences = admitted.differences(&moved);
                differences.extend(self.kept_work_differences(&held, archived, &moved)?);
                differences.extend(retiring.ignored_differences(&held)?);
                let known = retiring.not_restored.cloned().unwrap_or_default();
                differences.extend(known.gained(&now));
                Ok((differences, admitted.late_disposable(&moved)))
            });
        let (differences, late) = match compared {
            Ok(found) => found,
            Err(error) => {
                move_back(checkout, &held)?;
                return Err(error);
            }
        };
        if !differences.is_empty() {
            move_back(checkout, &held)?;
            return Ok(Err(ArchiveRefusal::SourceChanged {
                folder: checkout.name.clone(),
                differences,
            }));
        }
        store::move_aside(&held, &doomed)?;
        (self.checkpoint)(&format!("cleared:{}", checkout.name))?;
        delete_directory(&doomed)?;
        (self.checkpoint)(&format!("retired:{}", checkout.name))?;
        Ok(Ok(late
            .into_iter()
            .map(|path| format!("{}: {path}", checkout.name))
            .collect()))
    }
}

/// Renames `held` back to the place of `checkout`.
fn move_back(checkout: &Checkout, held: &Path) -> Result<(), Error> {
    store::move_aside(held, &checkout.path)
}
