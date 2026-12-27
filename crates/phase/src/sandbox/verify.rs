//! Checks the paths of a spec: [`check`] when the engine builds it, and
//! [`verify`] again in the launcher, just before it applies.

use std::path::{Path, PathBuf};

use super::program::without_data_volume;
use super::protected::Protected;
use super::{SandboxError, SandboxSpec, canonical, program};
use crate::printable::in_quotes;

/// Checks that no read or write path of `spec` reaches a protected path,
/// that no write path reaches a path the app may only read, neither
/// its own name nor the place that it resolves to, and that no write path
/// holds a read path. It compares a write path with those by name, without
/// macOS's data volume prefix. The engine checks a spec when it builds it,
/// and the launcher checks it again before it applies it.
///
/// # Errors
///
/// Returns [`SandboxError::Protected`] or [`SandboxError::ReadOnly`] for
/// the first path that reaches one.
pub(crate) fn check(spec: &SandboxSpec) -> Result<(), SandboxError> {
    for path in spec.read.iter().chain(&spec.write) {
        if let Some(found) = spec.protected.iter().find(|found| found.reached_by(path)) {
            return Err(SandboxError::Protected {
                allowed: path.clone(),
                protected: found.path.clone(),
            });
        }
    }
    for path in &spec.write {
        let write = without_data_volume(path);
        if let Some(found) = spec.read_only.iter().find(|read_only| {
            [read_only.to_path_buf(), canonical(read_only)]
                .iter()
                .any(|name| Protected::named(&without_data_volume(name)).reached_by(&write))
        }) {
            return Err(SandboxError::ReadOnly {
                allowed: path.clone(),
                read_only: found.clone(),
            });
        }
        if let Some(found) = spec
            .read
            .iter()
            .find(|read| without_data_volume(read).starts_with(&write))
        {
            return Err(SandboxError::ReadOnly {
                allowed: path.clone(),
                read_only: found.clone(),
            });
        }
    }
    Ok(())
}

/// Checks `spec` as the launcher sees it just before it applies it: each
/// read and write path still resolves to itself, so no symbolic link has
/// moved it since the engine built the spec, [`check`] still passes, and
/// the spec's `program` is still a regular file that it grants. Then it
/// creates each write directory that does not exist yet.
///
/// # Errors
///
/// Returns [`SandboxError::Moved`] for a path that resolves elsewhere, the
/// errors of [`check`], and [`SandboxError::Unusable`] for a directory that
/// cannot be created or a `program` that is no granted regular file.
pub(crate) fn verify(spec: &SandboxSpec) -> Result<(), SandboxError> {
    // The directories are created first, so no directory appears after the
    // check. Each name is created and opened without following a symbolic
    // link, so nothing is created through a link that the app planted.
    for path in &spec.write {
        create_dir_nofollow(path).map_err(|error| SandboxError::Unusable {
            path: path.clone(),
            reason: error.to_string(),
        })?;
    }
    for path in spec.read.iter().chain(&spec.write) {
        let now = canonical(path);
        if &now != path {
            return Err(SandboxError::Moved {
                path: path.clone(),
                now,
            });
        }
    }
    check(spec)?;
    program::check_launched(spec)?;
    for path in &spec.write {
        if let Some(dir) = shared_ancestor(path) {
            return Err(SandboxError::SharedDirectory {
                path: path.clone(),
                dir,
            });
        }
    }
    Ok(())
}

/// Creates the absolute directory `path` and each missing directory above
/// it with mode 0700, and returns it opened. Each name is opened with
/// `O_NOFOLLOW` and created with `mkdirat`, so a symbolic link anywhere in
/// the path is refused and nothing is created through one.
pub(super) fn create_dir_nofollow(path: &Path) -> std::io::Result<rustix::fd::OwnedFd> {
    use rustix::fs::{CWD, Mode, OFlags};
    use rustix::io::Errno;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut names = path.components();
    if names.next() != Some(std::path::Component::RootDir) {
        return Err(std::io::Error::other("the path is not absolute"));
    }
    let mut dir = rustix::fs::openat(CWD, "/", flags, Mode::empty())?;
    for name in names {
        let std::path::Component::Normal(name) = name else {
            return Err(std::io::Error::other("the path is not canonical"));
        };
        let opened = match rustix::fs::openat(&dir, name, flags, Mode::empty()) {
            Err(Errno::NOENT) => {
                match rustix::fs::mkdirat(&dir, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(errno) => return Err(errno.into()),
                }
                rustix::fs::openat(&dir, name, flags, Mode::empty())
            }
            other => other,
        };
        dir = opened.map_err(|errno| match errno {
            Errno::LOOP | Errno::NOTDIR => std::io::Error::other(format!(
                "{} is a symbolic link or not a directory",
                in_quotes(&Path::new(name).display())
            )),
            errno => errno.into(),
        })?;
    }
    Ok(dir)
}

/// Returns the first directory from the root down to `path` that is
/// sticky, group-writable or world-writable, such as `/tmp`, where another
/// user or process could replace a name with a symbolic link, or `None`.
pub(super) fn shared_ancestor(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    path.ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter_map(|dir| Some((dir, std::fs::symlink_metadata(dir).ok()?)))
        .find(|(_, metadata)| metadata.is_dir() && metadata.permissions().mode() & 0o1022 != 0)
        .map(|(dir, _)| dir.to_path_buf())
}

/// Reports whether `path` is UTF-8 and holds no quote, backslash or control
/// character, so a Seatbelt profile can hold it between quotes.
pub(super) fn is_profile_path(path: &Path) -> bool {
    path.to_str().is_some_and(|text| {
        !text
            .chars()
            .any(|character| character == '"' || character == '\\' || character.is_control())
    })
}
