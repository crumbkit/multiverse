//! Reads one workspace record and lists them all, and refuses a record of a
//! newer version, of another name or of too many bytes.

use std::io::{self, Read as _};
use std::path::Path;

use serde::Deserialize;

use super::records::EXTENSION;
use super::{Store, open, read_dir};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::{RECORD_VERSION, Workspace};

/// The most bytes of a record that the store reads. A larger record is
/// reported as corrupt.
pub const MOST_RECORD_BYTES: u64 = 1024 * 1024;

/// The records that [`Store::list`] found.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Records {
    /// Each record that the store could read, in name order.
    pub workspaces: Vec<Workspace>,
    /// The error of each record that the store could not read, such as
    /// [`Error::CorruptRecord`] or [`Error::NewerRecord`], in name order.
    pub problems: Vec<Error>,
}

/// The part of a record that the store reads first, so a record of a newer
/// version is refused before its other fields are read.
#[derive(Deserialize)]
struct Versioned {
    /// The record's version.
    version: u32,
}

impl Store {
    /// Returns every record in the store, in name order, and the error of
    /// each record that cannot be read, so one bad record does not hide
    /// the others. A store whose directory does not exist holds none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the directory cannot be
    /// read.
    pub fn list(&self) -> Result<Records, Error> {
        let unreadable = |source| Error::StateUnreadable {
            path: self.dir.clone(),
            source,
        };
        let entries = match read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Records {
                    workspaces: Vec::new(),
                    problems: Vec::new(),
                });
            }
            Err(error) => return Err(unreadable(error)),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry.map_err(unreadable)?.path();
            let is_record = path
                .extension()
                .is_some_and(|extension| extension == EXTENSION)
                && path
                    .file_name()
                    .is_some_and(|name| !name.to_string_lossy().starts_with('.'));
            if is_record {
                paths.push(path);
            }
        }
        paths.sort();
        let mut records = Records {
            workspaces: Vec::new(),
            problems: Vec::new(),
        };
        for path in paths {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            match read_record(&path).and_then(|found| matching(&path, &stem, found)) {
                Ok(Some(mut workspace)) => {
                    workspace.names = self.names.clone();
                    records.workspaces.push(workspace);
                }
                Ok(None) => {}
                Err(error) => records.problems.push(error),
            }
        }
        Ok(records)
    }

    /// Returns the record of `name`, or `None` when the store has none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the record cannot be read,
    /// [`Error::NewerRecord`] when a newer version of multiverse wrote it,
    /// [`Error::CorruptRecord`] when it is not a record, and
    /// [`Error::MismatchedRecord`] when it holds another name.
    pub fn read(&self, name: &WorkspaceName) -> Result<Option<Workspace>, Error> {
        let path = self.path(name);
        let found = read_record(&path)?;
        Ok(matching(&path, name.as_str(), found)?.map(|mut workspace| {
            workspace.names = self.names.clone();
            workspace
        }))
    }
}

/// Returns `found`, the record at `path`, when it holds the name `name`
/// that its file is named for, and [`Error::MismatchedRecord`] otherwise,
/// such as when a file system that ignores case opened `App.json` for
/// `app.json`.
fn matching(path: &Path, name: &str, found: Option<Workspace>) -> Result<Option<Workspace>, Error> {
    match found {
        Some(workspace) if workspace.name.as_str() != name => Err(Error::MismatchedRecord {
            path: path.to_path_buf(),
            name: workspace.name.to_string(),
        }),
        found => Ok(found),
    }
}

/// Returns the record at `path`, or `None` when no file is there.
fn read_record(path: &Path) -> Result<Option<Workspace>, Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: path.to_path_buf(),
        source,
    };
    let file = match open(path) {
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
    if versioned.version > RECORD_VERSION {
        return Err(Error::NewerRecord {
            path: path.to_path_buf(),
            version: versioned.version,
        });
    }
    Ok(Some(crate::printable::read_json(&bytes).map_err(corrupt)?))
}
