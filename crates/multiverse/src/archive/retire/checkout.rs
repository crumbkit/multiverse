//! Pinning one checkout's commits into its mirror and verifying the pins
//! resolve before any checkout directory is deleted.

use std::io;

use crate::archive::ArchivedCheckout;
use crate::backend::{Backend, RefHolder};
use crate::error::Error;
use crate::workspaces::{CheckoutRemoval, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Writes every pin of `archived`, the checkout that `planned` retires,
    /// and deletes any stale pin below its pin directory. The objects of a
    /// clone may exist only in the clone, so they are fetched into the mirror
    /// while the mirror's lock is held.
    pub(super) fn pin(
        &self,
        planned: &CheckoutRemoval,
        archived: &ArchivedCheckout,
    ) -> Result<(), Error> {
        let pins = archived.pins();
        let mirror = &archived.mirror;
        let holder = RefHolder::Mirror(mirror);
        let _lock = self.lock_mirror(mirror)?;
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

    /// Verifies that every pinned reference of `archived` resolves to the
    /// expected object id (commit or tag object) in its mirror before
    /// `archive.json` is written or any checkout is deleted.
    pub(super) fn verify_pins(&self, archived: &ArchivedCheckout) -> Result<(), Error> {
        let holder = RefHolder::Mirror(&archived.mirror);
        let dir = archived.pin_dir();
        let existing: std::collections::BTreeMap<String, String> = self
            .backend
            .refs_under(holder, dir)?
            .into_iter()
            .map(|(rest, oid)| (format!("{dir}{rest}"), oid))
            .collect();
        for (pin, expected) in archived.pins() {
            let resolved = existing.get(&pin).map(String::as_str);
            if resolved != Some(expected.as_str()) {
                return Err(Error::StateUnreadable {
                    path: archived.mirror.clone(),
                    source: io::Error::other(format!(
                        "archive pin {pin} did not resolve to {expected} (got {resolved:?})"
                    )),
                });
            }
        }
        Ok(())
    }
}
