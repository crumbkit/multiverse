//! The temporary index files in the directory of an archive, through which
//! it reads and commits the uncommitted work of its checkouts.
//!
//! The name of each holds the id of the process that made it, so a git that
//! a killed run left behind never writes the file of a later run. The
//! checkouts that are read at the same time each have a file of their own.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::store;

/// The name with which each temporary index and its lock file starts.
const WIP_INDEX: &str = "wip.index";

/// Reports whether `name`, in the directory of an archive, is a temporary
/// index of any run or the lock file that git makes beside one.
pub(super) fn is_wip_index(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(WIP_INDEX))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Returns the path of this run's temporary index in `dir`, the directory of
/// an archive, and deletes each one that an earlier run left there.
pub(super) fn fresh(dir: &Path) -> Result<PathBuf, Error> {
    let left = store::entries_if_present(dir).map_err(|source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in left {
        if !is_wip_index(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(Error::Unwritable { path, source }),
        }
    }
    Ok(dir.join(format!("{WIP_INDEX}.{}", std::process::id())))
}

/// Returns the path of the temporary index of the checkout at `place` in the
/// record, beside `index`, for checkouts that are read at the same time. git
/// adds `.lock` to the path of an index, so the number keeps one checkout's
/// lock file apart from another one's index, which a folder's name would not.
pub(in crate::archive) fn of_place(index: &Path, place: usize) -> PathBuf {
    index.with_added_extension(place.to_string())
}
