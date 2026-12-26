//! What mxv says about the finished archive of an earlier workspace, which
//! takes a dated name when a newer workspace of its name is archived.

use multiverse::{Archives, EarlierArchive};

/// Returns the clause that says that the earlier archive of `name` is called
/// `to` now, without a period.
pub(crate) fn moved(name: &str, to: &str) -> String {
    format!("the earlier archive of {name} is now {to}")
}

/// Warns that `earlier` has its dated name now, when `archives` says so. An
/// archive that ended after the move and before it archived the workspace
/// prints no result that says it, and the next run finds nothing to move.
pub(super) fn warn_if_moved(archives: &Archives, earlier: &EarlierArchive) {
    let id_at = |name| {
        let read = archives.read(name).ok().flatten();
        read.map(|archive| archive.id)
    };
    let (from, id) = (&earlier.archive.name, &earlier.archive.id);
    if id_at(&earlier.to).as_ref() == Some(id) && id_at(from).as_ref() != Some(id) {
        crate::warn(&[moved(from.as_str(), earlier.to.as_str())]);
    }
}
