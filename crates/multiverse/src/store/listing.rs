//! The entries of a directory: a listing of one that may not exist, and
//! the path of an entry relative to its checkout.

use std::fs;
use std::io;
use std::path::Path;

/// Returns each entry of the directory `dir`, in the order that the file
/// system gives them, or none when nothing is at `dir`.
///
/// # Errors
///
/// Returns the first error of reading `dir` or one of its entries, such as
/// `NotADirectory` when a file is at `dir`.
pub(crate) fn entries_if_present(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match super::read_dir(dir) {
        Ok(entries) => entries.collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Returns `path`, an entry below the checkout `root`, relative to `root`
/// as text, or `None` for the checkout's own `.git`, which a walk over the
/// checkout's files leaves out. A path that is not UTF-8 has each invalid
/// part replaced, as [`Path::to_string_lossy`] does.
pub(crate) fn relative_entry(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
    (relative != ".git").then(|| relative.into_owned())
}
