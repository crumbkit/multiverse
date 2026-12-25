//! The checks of a record that names a commit or a reference which mxv did not
//! write.

use std::path::Path;

use super::read::stays_inside;
use super::{Archive, RestoreMark};
use crate::error::Error;
use crate::host::{Host, HostName};
use crate::printable::in_quotes;

/// Returns the first start that `mark` gives for a branch and that is not the
/// archived commit of the checkout, because a restore creates a branch only
/// at its checkout's archived commit and undoing it deletes that branch.
pub(super) fn strange_start<'a>(archive: &Archive, mark: &'a RestoreMark) -> Option<&'a str> {
    mark.0
        .branches
        .iter()
        .zip(&archive.checkouts)
        .find_map(|(start, checkout)| start.as_deref().filter(|start| *start != checkout.commit))
}

/// Reports whether `reference`, a reference from a record, lies below
/// `refs/<host>/<kind>/` for some valid host name, such as below
/// `refs/mxv/archives/` for the kind `archives`.
pub(super) fn below_a_host(reference: &str, kind: &str) -> bool {
    reference
        .strip_prefix("refs/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(name, rest)| {
            HostName::new(name).is_ok()
                && rest
                    .strip_prefix(kind)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .is_some_and(stays_inside)
        })
}

/// Returns the error of the record `archive` at `path` when one of its
/// pins or kept references lies outside `host`'s namespaces, as when
/// another host wrote it, or `None` when every one lies inside. A host
/// never pins, restores or deletes another host's references.
pub(super) fn foreign_reference(archive: &Archive, host: &Host, path: &Path) -> Option<Error> {
    let pins = host.pin_namespace();
    let kept = host.kept_namespace();
    let pin = archive
        .checkouts
        .iter()
        .map(|checkout| checkout.pin.as_str())
        .find(|pin| !pin.starts_with(&pins));
    let restored = archive.restoring.as_ref().and_then(|mark| {
        mark.0
            .refs
            .iter()
            .map(|(_, reference)| reference.as_str())
            .find(|reference| !reference.starts_with(&kept))
    });
    let (reference, namespace) = match (pin, restored) {
        (Some(pin), _) => (pin, pins),
        (None, Some(reference)) => (reference, kept),
        (None, None) => return None,
    };
    Some(Error::CorruptRecord {
        path: path.to_path_buf(),
        source: serde::de::Error::custom(format!(
            "the reference {reference} is not below {namespace}, so another host wrote the archive",
            namespace = in_quotes(&namespace),
            reference = in_quotes(&reference)
        )),
    })
}
