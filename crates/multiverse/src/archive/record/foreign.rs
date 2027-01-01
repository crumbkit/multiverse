//! The check of a restore mark that names a branch start which mxv did not
//! write.

use super::{Archive, RestoreMark};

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
