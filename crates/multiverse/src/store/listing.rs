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
