//! Reading an archive record and checking what it names.

use std::io::{self, Read as _};
use std::path::{Component, Path};

use serde::Deserialize;

use super::{Archive, KeptRef};
use crate::archive::{ARCHIVE_VERSION, PIN_NAMESPACE};
use crate::error::Error;
use crate::printable::{in_quotes, path_in_quotes};
use crate::record::WORKSPACE_CLONE_KIND;
use crate::store::{self, MOST_RECORD_BYTES};

/// The part of a record that is read first, so a record of a newer version
/// or a legacy worktree archive is refused before its other fields are read.
#[derive(Deserialize)]
struct Header {
    /// The record's version.
    version: u32,
    /// The archive's kind (`"clone"`, or `"worktree"` / absent for a legacy
    /// worktree archive).
    #[serde(default)]
    kind: Option<String>,
    /// The workspace path named by the archive.
    #[serde(default)]
    path: Option<std::path::PathBuf>,
}

/// Returns the archive record at `path`, or `None` when no file is there.
pub(super) fn read_record(path: &Path) -> Result<Option<Archive>, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: path.to_path_buf(),
        source,
    };
    let file = match store::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let mut bytes = Vec::new();
    file.take(MOST_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let corrupt = |source| Error::CorruptRecord {
        path: path.to_path_buf(),
        source,
    };
    let header: Header = crate::printable::read_json(&bytes).map_err(corrupt)?;
    if header.version > ARCHIVE_VERSION {
        return Err(Error::NewerRecord {
            path: path.to_path_buf(),
            version: header.version,
        });
    }
    if header.kind.as_deref() != Some(WORKSPACE_CLONE_KIND) {
        if header.kind.is_none() || header.kind.as_deref() == Some("worktree") {
            let place = header
                .path
                .as_deref()
                .map_or_else(|| path_in_quotes(path), path_in_quotes);
            return Err(corrupt(serde::de::Error::custom(format!(
                "legacy git worktree archives are no longer supported; no files were touched — inspect any pins or files for {place} and move this archive record aside"
            ))));
        }
        return Err(corrupt(serde::de::Error::custom(format!(
            "unknown archive kind {}",
            in_quotes(header.kind.as_deref().unwrap_or_default())
        ))));
    }
    // `ArchiveId` refuses an id that is not 32 lowercase hex digits.
    let archive: Archive = crate::printable::read_json(&bytes).map_err(corrupt)?;
    if let Some(entry) = archive.root.iter().find(|entry| !stays_inside(&entry.path)) {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the root entry {} leaves the workspace's directory",
            in_quotes(&entry.path)
        ))));
    }
    if let Some(entry) = archive
        .ignored
        .iter()
        .find(|entry| !stays_inside(&entry.path))
    {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the ignored entry {} leaves the workspace's directory",
            in_quotes(&entry.path)
        ))));
    }
    for checkout in &archive.checkouts {
        if !inside_workspace(&archive.path, &checkout.path) {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the checkout {} leaves the workspace's directory",
                in_quotes(&checkout.folder)
            ))));
        }
        if let Some(commit) = checkout
            .kept
            .orphans
            .iter()
            .find(|commit| KeptRef::of_commit(commit).is_err())
        {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the orphan {commit} of the checkout {} does not name a kept reference",
                in_quotes(&checkout.folder),
                commit = in_quotes(&commit)
            ))));
        }
        if !checkout
            .pin
            .strip_prefix(PIN_NAMESPACE)
            .is_some_and(stays_inside)
        {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the pin {} leaves {PIN_NAMESPACE}",
                in_quotes(&checkout.pin)
            ))));
        }
        if let Some(name) = checkout.kept.escaping_name() {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the kept reference {name} of the checkout {} leaves its namespace",
                in_quotes(&checkout.folder),
                name = in_quotes(&name)
            ))));
        }
    }
    Ok(Some(archive))
}

/// Reports whether `path`, a checkout's path from a record, is the
/// workspace's directory `workspace` or lies below it. An old workspace's
/// checkout can be the directory itself.
fn inside_workspace(workspace: &Path, path: &Path) -> bool {
    path.strip_prefix(workspace).is_ok_and(|below| {
        below
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    })
}

/// Reports whether `path`, a path from a record, names something below the
/// directory that it is joined to.
pub(super) fn stays_inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}
