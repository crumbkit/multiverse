//! Reading an archive record and checking what it names.

use std::io::{self, Read as _};
use std::path::{Component, Path};

use serde::Deserialize;

use super::foreign::{below_a_host, strange_start};
use super::{Archive, KeptRef};
use crate::archive::ARCHIVE_VERSION;
use crate::error::Error;
use crate::host::Host;
use crate::printable::in_quotes;
use crate::record::WorkspaceKind;
use crate::store::{self, MOST_RECORD_BYTES};

/// The part of a record that is read first, so a record of a newer version
/// is refused before its other fields are read.
#[derive(Deserialize)]
struct Versioned {
    /// The record's version.
    version: u32,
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
    let versioned: Versioned = crate::printable::read_json(&bytes).map_err(corrupt)?;
    if versioned.version > ARCHIVE_VERSION {
        return Err(Error::NewerRecord {
            path: path.to_path_buf(),
            version: versioned.version,
        });
    }
    // `ArchiveId` refuses an id that is not 32 lowercase hex digits.
    let archive: Archive = crate::printable::read_json(&bytes).map_err(corrupt)?;
    if let Some(entry) = archive.root.iter().find(|entry| !stays_inside(&entry.path)) {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the root entry {} leaves the workspace's directory",
            in_quotes(&entry.path)
        ))));
    }
    if let Some(file) = archive
        .host_files
        .iter()
        .find(|file| !stays_inside(&file.path))
    {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the host file {} leaves the archive's host directory",
            in_quotes(&file.path)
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
    let stranger = archive
        .restoring
        .as_ref()
        .and_then(|mark| strange_start(&archive, mark));
    if let Some(start) = stranger {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the restore mark says a branch started at {start}, which is not its checkout's archived commit"
        ))));
    }
    if let Some(mark) = &archive.restoring
        && let Some((repository, _)) = mark.0.refs.iter().find(|(repository, _)| {
            !archive
                .checkouts
                .iter()
                .any(|checkout| checkout.source == *repository)
        })
    {
        return Err(corrupt(serde::de::Error::custom(format!(
            "the restore mark names the repository {}, which is no checkout's source",
            in_quotes(&repository.display())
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
            .find(|commit| KeptRef::of_commit(&Host::mxv(), commit).is_err())
        {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the orphan {commit} of the checkout {} does not name a kept reference",
                in_quotes(&checkout.folder),
                commit = in_quotes(&commit)
            ))));
        }
        if !below_a_host(&checkout.pin, "archives") {
            return Err(corrupt(serde::de::Error::custom(format!(
                "the pin {} leaves refs/<host>/archives/",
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
        // `mxv restore` rebuilds a checkout with a mirror as a clone and
        // one without as a worktree, so a checkout that does not match the
        // archive's kind would give a workspace record that the store
        // reads as corrupt.
        match (archive.kind, &checkout.mirror) {
            (WorkspaceKind::Clone, None) => {
                return Err(corrupt(serde::de::Error::custom(format!(
                    "the checkout {} of an archive of clones names no mirror",
                    in_quotes(&checkout.folder)
                ))));
            }
            (WorkspaceKind::Worktree, Some(_)) => {
                return Err(corrupt(serde::de::Error::custom(format!(
                    "the checkout {} of an archive of worktrees names a mirror",
                    in_quotes(&checkout.folder)
                ))));
            }
            (WorkspaceKind::Clone, Some(_)) | (WorkspaceKind::Worktree, None) => {}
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
