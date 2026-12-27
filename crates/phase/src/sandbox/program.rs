//! The grant of the program that a sandboxed `exec` names, and the
//! launcher's check of the file that it execs in that program's place.
//!
//! From nono 0.82 the macOS profile lets a sandboxed process exec only a
//! program inside a path it may read, as Landlock's read grant already did
//! on Linux. The spec of a keeper grants read of the process's own
//! program, and an `exec`, whose spec leaves that program out, adds read
//! of the program its request names before the launcher starts it. Each
//! grant covers that one file and nothing else in its directory. A program
//! that is not an executable regular file, or that lies inside a path the
//! app may write, gets no grant: the first cannot run, and the write
//! grant already lets the app read and exec the second.
//!
//! The spec also names that file as its `program`, and the launcher execs
//! the file by that canonical path, with the name the command gave as its
//! first argument. A symbolic link on the way to the program that changes
//! after phase granted the file, for example one that a sandboxed process
//! flips between a file it wants to read and a script of its own, then
//! cannot make the launcher run another file with the grant: the canonical
//! path holds no link, and the launcher checks just before it execs that
//! the path is still a regular file that the spec grants.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::inside::{is_inside, may_be_inside};
use super::linked::same_entry;
use super::{SandboxError, SandboxSpec, canonical, check, is_profile_path};

/// The most symbolic links that resolving one path follows, as the
/// kernel's limit.
pub(super) const MAX_LINKS: usize = 40;

/// Adds to `spec` read of the file that `program`, the first word of an
/// `exec`'s command, resolves to, and the metadata of each symbolic link
/// that resolving it follows, so the macOS profile lets the launcher reach
/// and exec the file, and names the file as the spec's `program`. A
/// relative `program` resolves against `dir`, the absolute directory that
/// the command starts in. Then it checks the spec again.
///
/// The spec's `program` is cleared first, because the spec came from the
/// process's own, whose program is not the `exec`'s. A `program` without
/// a slash is a `PATH` lookup, whose directories the spec already grants,
/// so it adds nothing. [`resolve`] decides what else adds nothing. `writes`
/// holds the paths that the sandboxed apps of the plan may write.
///
/// # Errors
///
/// Returns [`SandboxError::Protected`] when the file or a link on the way
/// to it lies inside a protected path, or inside a path that the spec
/// denies and outside every grant that the profile allows again inside
/// it, and [`SandboxError::Unwritable`] when a path cannot be written into
/// the macOS profile.
pub(crate) fn grant_program(
    spec: &mut SandboxSpec,
    program: &str,
    dir: &Path,
    writes: &BTreeSet<PathBuf>,
) -> Result<(), SandboxError> {
    spec.program = None;
    let named = dir.join(program);
    if !program.contains('/') || !named.is_absolute() {
        return Ok(());
    }
    let Some(Resolved { file, links }) = resolve(spec, &named, writes)? else {
        return Ok(());
    };
    for path in links.iter().chain([&file]) {
        if !is_profile_path(path) {
            return Err(SandboxError::Unwritable(path.clone()));
        }
    }
    spec.metadata.extend(links);
    add_file(spec, file, writes);
    check(spec)
}

/// Grants `spec`, a keeper's spec that does not yet name its program, the
/// file that the first word of `run`, the keeper's command, resolves to
/// when that word is an absolute path: read of the file, and the file as
/// the spec's `program`, which the launcher execs in its place. It judges
/// the program as [`grant_program`] does, through [`resolve`], but adds no
/// link metadata, because the launcher execs the file by its canonical
/// path and needs none, and the launch digest of a keeper whose program
/// passes then stays what it was before these checks.
///
/// # Errors
///
/// Returns [`SandboxError::Protected`] when the file or a link on the way
/// to it lies inside a protected or denied path, as [`grant_program`]
/// does.
pub(crate) fn grant_keeper_program(
    spec: &mut SandboxSpec,
    run: &[String],
    writes: &BTreeSet<PathBuf>,
) -> Result<(), SandboxError> {
    let Some(program) = run.first().map(Path::new) else {
        return Ok(());
    };
    if !program.is_absolute() {
        return Ok(());
    }
    if let Some(Resolved { file, .. }) = resolve(spec, program, writes)? {
        add_file(spec, file, writes);
    }
    Ok(())
}

/// Adds `file` to `spec` as its program, with read of it. A file inside one
/// of `writes` that a grant of the spec already covers gets no read of its
/// own, because another app may put a link in its place after the
/// launcher's checks.
fn add_file(spec: &mut SandboxSpec, file: PathBuf, writes: &BTreeSet<PathBuf>) {
    if !(may_be_inside(&file, writes) && is_read(spec, &file)) {
        spec.read.insert(file.clone());
    }
    spec.program = Some(file);
}

/// Reports whether `spec` grants read of `file`, by itself or by a directory
/// above it.
fn is_read(spec: &SandboxSpec, file: &Path) -> bool {
    spec.read.iter().any(|read| file.starts_with(read))
}

/// The regular file that a program's path resolves to, and the symbolic
/// links that resolving it followed, from one walk of the path.
struct Resolved {
    /// The file, canonical.
    file: PathBuf,
    /// Each link, as its directory resolved, in the case the disk
    /// stores, and its own name.
    links: Vec<PathBuf>,
}

/// Resolves `named`, an absolute path, in one walk, and judges the file
/// and the links that the walk followed against `spec`. Each path is
/// judged and granted by its plain spelling, without macOS's data volume
/// prefix, as [`plain`] says. The file granted and the links judged come
/// from the same walk.
///
/// Returns `None`, so the caller grants nothing, in four cases. The walk
/// finds no regular file. The walk and the kernel's own resolution
/// disagree, which means a name on the way changed while phase looked.
/// The file lies inside a path the app may write, or a link on the way lies
/// inside a path that any app of `writes` may write:
/// the app could point such a link at any file it wants to read, or swap
/// such a file for a link after the launcher's checks, and the grant of
/// the path it may write already lets it read and exec a file there. Or
/// no user may execute the file, so it cannot run, and its read would only
/// let the app read it.
///
/// # Errors
///
/// Returns [`SandboxError::Protected`] when the file or a link on the way
/// lies inside a protected path, outside its exceptions, or inside a path
/// that the spec denies and outside every grant that the profile allows
/// again inside it.
fn resolve(
    spec: &SandboxSpec,
    named: &Path,
    writes: &BTreeSet<PathBuf>,
) -> Result<Option<Resolved>, SandboxError> {
    let Some(walked) = walk(named) else {
        return Ok(None);
    };
    if walked.file != canonical(named)
        || !std::fs::symlink_metadata(&walked.file).is_ok_and(|metadata| metadata.is_file())
    {
        return Ok(None);
    }
    let walked = Resolved {
        file: plain(&walked.file),
        links: walked.links.iter().map(|link| plain(link)).collect(),
    };
    for path in walked.links.iter().chain([&walked.file]) {
        if let Some(protected) = protected_by(spec, path).or_else(|| denied_by(spec, path)) {
            return Err(SandboxError::Protected {
                allowed: path.clone(),
                protected,
            });
        }
    }
    if walked
        .links
        .iter()
        .chain([&walked.file])
        .any(|path| may_be_inside(path, &spec.write))
        || walked.links.iter().any(|link| may_be_inside(link, writes))
        || !is_executable(&walked.file)
    {
        return Ok(None);
    }
    Ok(Some(walked))
}

/// Reports whether `path` is a regular file, not a link, with an execute
/// bit for some user, so that a process could exec it.
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// The prefix of macOS's data volume, through which `realpath` may spell a
/// path that the system volume's firmlinks also reach, such as
/// `/System/Volumes/Data/Users/…` for `/Users/…`.
#[cfg(target_os = "macos")]
const DATA_VOLUME: &str = "/System/Volumes/Data";

/// Returns `path`, canonical, without macOS's data volume prefix when the
/// path that remains names the same file, as it does through a firmlink
/// such as `/Users`. The protected, denied and writable paths are spelled
/// that way, and Seatbelt matches a file by that spelling, so phase judges
/// and grants a program by it. A path that the prefix does not start, or
/// whose plain spelling names another file or none, stays as it is.
pub(super) fn plain(path: &Path) -> PathBuf {
    let plain = without_data_volume(path);
    if same_entry(path, &plain) {
        return plain;
    }
    path.to_path_buf()
}

/// Returns `path` without macOS's data volume prefix, whatever the disk
/// holds there, so it suits a comparison and no grant.
pub(super) fn without_data_volume(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Ok(rest) = path.strip_prefix(DATA_VOLUME)
        && !rest.as_os_str().is_empty()
    {
        return Path::new("/").join(rest);
    }
    path.to_path_buf()
}

/// Checks the spec's `program` as the launcher sees it just before it
/// execs it: the path still resolves to itself, so no symbolic link lies
/// on it, it is a regular file, and the spec grants read of it.
///
/// # Errors
///
/// Returns [`SandboxError::Moved`] when the path resolves elsewhere, and
/// [`SandboxError::Unusable`] when it is not a regular file or the spec
/// does not grant it.
pub(crate) fn check_launched(spec: &SandboxSpec) -> Result<(), SandboxError> {
    let Some(program) = &spec.program else {
        return Ok(());
    };
    let unusable = |reason: &str| SandboxError::Unusable {
        path: program.clone(),
        reason: reason.to_owned(),
    };
    let now = canonical(program);
    if &now != program {
        return Err(SandboxError::Moved {
            path: program.clone(),
            now,
        });
    }
    if !std::fs::symlink_metadata(program).is_ok_and(|metadata| metadata.is_file()) {
        return Err(unusable("it is not a regular file"));
    }
    if !is_read(spec, program) {
        return Err(unusable("the sandbox does not grant read of it"));
    }
    Ok(())
}

/// Resolves `path`, an absolute path, one name at a time, as the kernel
/// does, and returns the path it reaches with each symbolic link it
/// follows on the way, in order: the links of the directories on the way
/// as well as that of the last name. Each name that is not a link is
/// taken in the case the disk stores, so each link's path is its
/// directory resolved, in that case, joined with the link's own name, and
/// compares with the spec's canonical paths. Returns `None` when a name
/// does not exist, when it follows more than [`MAX_LINKS`] links, or when
/// a name that was not a link resolves elsewhere a moment later, because
/// a link replaced it.
///
/// Only a name's letter case is matched loosely, and only for a UTF-8
/// name; a name that the disk stores in another Unicode normalisation
/// form than the path gives, which APFS also treats as the same name,
/// makes this return `None`, so the caller grants nothing. Matching it
/// would need the name the directory stores, which `getattrlist` returns.
fn walk(path: &Path) -> Option<Resolved> {
    let mut links = Vec::new();
    let mut resolved = PathBuf::from("/");
    let mut pending: VecDeque<OsString> = path
        .components()
        .map(|component| component.as_os_str().to_owned())
        .collect();
    while let Some(name) = pending.pop_front() {
        if name == "/" {
            resolved = PathBuf::from("/");
        } else if name == ".." {
            resolved.pop();
        } else if name != "." {
            let next = resolved.join(&name);
            if let Ok(target) = std::fs::read_link(&next) {
                if links.len() == MAX_LINKS {
                    return None;
                }
                links.push(next);
                for component in target.components().rev() {
                    pending.push_front(component.as_os_str().to_owned());
                }
            } else {
                resolved = on_disk(&resolved, &name)?;
            }
        }
    }
    Some(Resolved {
        file: resolved,
        links,
    })
}

/// Returns `dir`, a path that holds no link and is in the case the disk
/// stores, joined with `name`, a name in it that was not a link, in the
/// case the disk stores. Returns `None` when the name does not exist or
/// resolves outside `dir` or to another name, as it does when a link
/// replaced it after the caller looked.
fn on_disk(dir: &Path, name: &OsStr) -> Option<PathBuf> {
    let found = dir.join(name).canonicalize().ok()?;
    let same = found.parent() == Some(dir)
        && found.file_name().is_some_and(|stored| {
            stored == name
                || stored
                    .to_str()
                    .zip(name.to_str())
                    .is_some_and(|(stored, name)| stored.to_lowercase() == name.to_lowercase())
        });
    same.then_some(found)
}

/// Returns `program` and each path that its chain of symbolic links passes
/// through, ending at the file it resolves to. A chain longer than 40
/// links stops there, as the kernel's does.
pub(super) fn link_chain(program: &Path) -> Vec<PathBuf> {
    let mut chain = vec![program.to_path_buf()];
    let mut current = program.to_path_buf();
    for _ in 0..40 {
        let Ok(target) = std::fs::read_link(&current) else {
            break;
        };
        current = match current.parent() {
            Some(parent) if target.is_relative() => parent.join(target),
            _ => target,
        };
        chain.push(current.clone());
    }
    chain.push(canonical(program));
    chain
}

/// Returns the protected path of `spec` that `path` lies inside, outside
/// that path's exceptions. A link or a file covers no protected path, so
/// unlike [`check`] this does not ask whether `path` covers one.
fn protected_by(spec: &SandboxSpec, path: &Path) -> Option<PathBuf> {
    spec.protected
        .iter()
        .find(|found| {
            is_inside(path, &found.path)
                && !found.except.iter().any(|except| is_inside(path, except))
        })
        .map(|found| found.path.clone())
}

/// Returns the path of `spec.deny` that holds `file`, unless a read or
/// write grant inside that path, which the macOS profile allows again,
/// also holds it. [`protected_by`] judges the protected paths with their
/// exceptions, so this covers the other denied paths, such as
/// `/usr/local/etc` and an OpenSSL directory's `private`.
fn denied_by(spec: &SandboxSpec, file: &Path) -> Option<PathBuf> {
    spec.deny
        .iter()
        .filter(|deny| is_inside(file, deny))
        .find(|deny| {
            !spec
                .read
                .iter()
                .chain(&spec.write)
                .any(|grant| grant.starts_with(deny) && is_inside(file, grant))
        })
        .cloned()
}
