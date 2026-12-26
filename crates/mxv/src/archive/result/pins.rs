//! Where an archive keeps each checkout's commit, and which commits exist
//! only on this machine.

use multiverse::ArchivedCheckout;
use schemars::JsonSchema;
use serde::Serialize;

/// Where one checkout's commit is kept.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PinRow {
    /// The checkout's folder.
    pub(in crate::archive) folder: String,
    /// The branch of the checkout, or null for a detached `HEAD`.
    pub(in crate::archive) branch: Option<String>,
    /// The commit that the checkout's `HEAD` named.
    pub(in crate::archive) commit: String,
    /// The repository or mirror that holds the reference.
    pub(in crate::archive) repository: String,
    /// The reference that keeps the commit.
    pub(in crate::archive) reference: String,
}

/// Returns where each checkout's commit is kept.
pub(super) fn pin_rows(checkouts: &[ArchivedCheckout]) -> Vec<PinRow> {
    checkouts
        .iter()
        .map(|checkout| PinRow {
            folder: checkout.folder.clone(),
            branch: (!checkout.detached).then(|| checkout.branch.clone()),
            commit: checkout.commit.clone(),
            repository: checkout.pin_repository().display().to_string(),
            reference: checkout.pin.clone(),
        })
        .collect()
}

/// Returns each commit that exists only on this machine, with the
/// checkout's folder in front.
pub(super) fn local_only(checkouts: &[ArchivedCheckout]) -> Vec<String> {
    checkouts
        .iter()
        .flat_map(|checkout| {
            checkout
                .local_only
                .iter()
                .map(|commit| format!("{}: {commit}", checkout.folder))
        })
        .collect()
}
