//! Paths resolved by their text alone, without reading the file system.

use std::path::{Component, Path, PathBuf};

#[cfg(test)]
mod tests;

/// Returns `path` with each `.` dropped and each `..` removing the name
/// before it, without reading the file system, as git resolves a relative
/// origin path against its repository. A `..` at the root stays at the
/// root, and a `..` with no name before it in a relative path is dropped.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                resolved.push(other)
            }
        }
    }
    resolved
}
