//! The git directories of a clone and of the submodules it has initialised.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::store;

/// Returns the git directory of the clone at `checkout`, followed by the
/// git directory of each submodule that the clone has initialised, which
/// git keeps below `.git/modules`, at any depth. A submodule's commits
/// live only in its git directory, so deleting the clone loses them too.
/// A worktree or a submodule has a file named `.git`, so its `.git/modules`
/// is no directory and it adds no submodules here.
pub(super) fn git_dirs(checkout: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut dirs = vec![checkout.to_path_buf()];
    dirs.extend(module_dirs(&checkout.join(".git").join("modules"))?);
    Ok(dirs)
}

/// Reports whether `dir` is the git directory of a submodule: a directory
/// with a `HEAD` file below a `modules` directory of a git directory.
pub(super) fn is_module_git_dir(dir: &Path) -> bool {
    dir.join("HEAD").is_file()
        && dir.ancestors().skip(1).any(|ancestor| {
            ancestor.file_name() == Some(OsStr::new("modules"))
                && ancestor
                    .parent()
                    .is_some_and(|parent| parent.join("HEAD").is_file())
        })
}

/// Returns the git directory of each submodule below `modules`, the
/// `modules` directory of a git directory, at any depth.
pub(super) fn module_dirs(modules: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut dirs = Vec::new();
    let mut pending = vec![modules.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match store::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(source) => return Err(Error::Inaccessible { path: dir, source }),
        };
        for entry in entries {
            let entry = entry.map_err(|source| Error::Inaccessible {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            let is_dir = entry
                .file_type()
                .map_err(|source| Error::Inaccessible {
                    path: path.clone(),
                    source,
                })?
                .is_dir();
            if !is_dir {
                continue;
            }
            if path.join("HEAD").is_file() && path.join("objects").is_dir() {
                pending.push(path.join("modules"));
                dirs.push(path);
            } else {
                pending.push(path);
            }
        }
    }
    Ok(dirs)
}
