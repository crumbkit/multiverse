//! The grant of the program that a sandboxed `exec` names.
//!
//! From nono 0.82 the macOS profile lets a sandboxed process exec only a
//! program inside a path it may read, as Landlock's read grant already did
//! on Linux. The spec of a process grants read of the process's own
//! program, so an `exec` adds read of the program its request names before
//! the launcher starts it. The grant covers that one file and nothing else
//! in its directory.

use std::path::{Path, PathBuf};

use super::{SandboxError, SandboxSpec, canonical, check, is_profile_path, link_chain};

/// Adds to `spec` read of the file that `program`, the first word of an
/// `exec`'s command, resolves to, and the metadata of each symbolic link
/// on the way there, so the macOS profile lets the launcher follow the
/// links and exec the file. A relative `program` resolves against `dir`,
/// the directory that the command starts in. Then it checks the spec
/// again.
///
/// A `program` without a slash is a `PATH` lookup, whose directories the
/// spec already grants, so it adds nothing. Nor does a `program` that
/// resolves to no file, such as a missing path or a directory; the
/// launcher's exec of it then fails.
///
/// # Errors
///
/// Returns [`SandboxError::Protected`] when the file reaches a protected
/// path, or lies inside a path that the spec denies and outside every
/// grant that the profile allows again inside it, and
/// [`SandboxError::Unwritable`] when a path cannot be written into the
/// macOS profile.
pub(crate) fn grant_program(
    spec: &mut SandboxSpec,
    program: &str,
    dir: &Path,
) -> Result<(), SandboxError> {
    if !program.contains('/') {
        return Ok(());
    }
    let named = dir.join(program);
    let resolved = canonical(&named);
    if !resolved.is_file() {
        return Ok(());
    }
    if let Some(denied) = denied_by(spec, &resolved) {
        return Err(SandboxError::Protected {
            allowed: resolved,
            protected: denied,
        });
    }
    let links: Vec<PathBuf> = link_chain(&named)
        .iter()
        .filter(|path| path.is_symlink())
        .filter_map(|path| Some(canonical(path.parent()?).join(path.file_name()?)))
        .collect();
    for path in links.iter().chain([&resolved]) {
        if !is_profile_path(path) {
            return Err(SandboxError::Unwritable(path.clone()));
        }
    }
    spec.metadata.extend(links);
    spec.read.insert(resolved);
    check(spec)
}

/// Returns the path of `spec.deny` that holds `file`, unless a read or
/// write grant inside that path, which the macOS profile allows again,
/// also holds it. [`check`] judges the protected paths with their
/// exceptions, so this covers the other denied paths, such as
/// `/usr/local/etc` and an OpenSSL directory's `private`.
fn denied_by(spec: &SandboxSpec, file: &Path) -> Option<PathBuf> {
    spec.deny
        .iter()
        .filter(|deny| file.starts_with(deny))
        .find(|deny| {
            !spec
                .read
                .iter()
                .chain(&spec.write)
                .any(|grant| grant.starts_with(deny) && file.starts_with(grant))
        })
        .cloned()
}
