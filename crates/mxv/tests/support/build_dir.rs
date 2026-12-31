//! The folder of the end-to-end tests whose sandboxed processes write files. The
//! sandbox protects the per-user temporary directory, so they cannot lie there.

use std::fs;
use std::path::{Path, PathBuf};

use multiverse::MARKER_FILE;
use tempfile::TempDir;

/// Returns the build's own temporary directory. When it lies in a workspace of the
/// person who runs the tests, `mxv new` refuses each repository in it, because the
/// checkout around the repository does not keep it. The folder is then
/// `~/.cache/mxv-tests`.
pub(crate) fn folder() -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"));
    if !target.ancestors().any(|up| up.join(MARKER_FILE).is_file()) {
        return target.to_path_buf();
    }
    let folder = std::env::home_dir().unwrap().join(".cache/mxv-tests");
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Makes a temporary directory in [`folder`], which goes when it is dropped.
pub(crate) fn test_dir() -> TempDir {
    tempfile::tempdir_in(folder()).unwrap()
}
