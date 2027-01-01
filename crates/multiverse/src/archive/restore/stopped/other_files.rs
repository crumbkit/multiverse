//! Finding the files in a stopped restore's directory that the restore did
//! not write.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, RestoreMark};
use crate::error::Error;
use crate::marker::MARKER_FILE;
use crate::store;
use crate::workspaces::{Entry, MadeSoFar, beside};

/// What is at the path of the directory that a stopped restore made and
/// that the restore did not make, so mxv deletes nothing there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OtherFiles {
    /// A symbolic link is at the directory's own path, such as one that a
    /// person left after moving the directory away. Deleting through it
    /// would delete files in the directory that it points to.
    Link,
    /// The directory holds these entries, relative to it and in sorted
    /// order. A directory that the restore's mark does not account for is
    /// named once, without its contents.
    Entries(Vec<String>),
}

impl OtherFiles {
    /// Returns the entries inside the directory, which are none for a link
    /// at its path.
    #[must_use]
    pub fn entries(&self) -> &[String] {
        match self {
            Self::Link => &[],
            Self::Entries(paths) => paths,
        }
    }
}

impl fmt::Display for OtherFiles {
    /// Writes the end of a sentence that starts with the directory.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kept = "so mxv deleted nothing and kept the record of what the restore made";
        match self {
            Self::Link => write!(formatter, "where a symbolic link is now, {kept}"),
            Self::Entries(paths) => write!(
                formatter,
                "which now holds entries that the restore did not make, {kept}: {}",
                paths
                    .iter()
                    .map(crate::printable::in_quotes)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// Refuses with [`Error::StoppedRestoreHoldsOtherFiles`] when the mark of
/// `archive` says that its stopped restore made the workspace's directory,
/// and a symbolic link is at its path now or the directory holds an entry
/// that the mark does not account for, returning the exact accounted
/// temporary files observed during the scan so cleanup deletes only those
/// entries rather than re-scanning.
pub(super) fn refuse_other_files_and_temps(archive: &Archive) -> Result<Vec<PathBuf>, Error> {
    let Some(RestoreMark(made)) = &archive.restoring else {
        return Ok(Vec::new());
    };
    if !made.directory {
        return Ok(Vec::new());
    }
    let found = if Entry::at(&archive.path)? == Entry::Link {
        OtherFiles::Link
    } else {
        let (paths, temps) = other_files_and_temps(archive, made)?;
        if paths.is_empty() {
            return Ok(temps);
        }
        OtherFiles::Entries(paths)
    };
    Err(Error::StoppedRestoreHoldsOtherFiles {
        name: archive.name.clone(),
        path: archive.path.clone(),
        found,
    })
}

/// Refuses with [`Error::StoppedRestoreHoldsOtherFiles`] when the mark of
/// `archive` says that its stopped restore made the workspace's directory,
/// and a symbolic link is at its path now or the directory holds an entry
/// that the mark does not account for. A directory that the restore made
/// holds only what the run wrote, so a link or any other entry is the
/// person's, and deleting the directory would lose it or what it points to.
///
/// # Errors
///
/// Returns the refusal, [`Error::Inaccessible`] when mxv cannot tell what is
/// at the path, and [`Error::StateUnreadable`] when a directory cannot be
/// read.
pub(in crate::archive::restore) fn refuse_other_files(archive: &Archive) -> Result<(), Error> {
    refuse_other_files_and_temps(archive).map(|_| ())
}

/// What the mark of a stopped restore accounts for in the workspace's
/// directory.
struct Accounted {
    /// Each checkout that the run started, and the name that an undo that
    /// stopped partway moved it aside to. Everything inside belongs to the
    /// run.
    whole: Vec<PathBuf>,
    /// Each file that the run wrote at the root: `AGENTS.md`, the manifest,
    /// and the marker.
    files: Vec<PathBuf>,
}

/// Returns each entry of the directory of `archive` that `made` does not
/// account for, relative to the directory and sorted, together with the exact
/// accounted temporary files observed during the scan. The mark accounts
/// for each checkout that the run started, `AGENTS.md` and the manifest
/// once the run marked them as written, the marker once it did, and the
/// temporary file `.<name>.<pid>.<n>.tmp` or `.<name>.<pid>.tmp` that a
/// write of one of those files leaves when it stops.
fn other_files_and_temps(
    archive: &Archive,
    made: &MadeSoFar,
) -> Result<(Vec<String>, Vec<PathBuf>), Error> {
    let accounted = accounted_entries(archive, made);
    let mut found = Vec::new();
    let mut temps = Vec::new();
    find_other_files(&archive.path, "", &accounted, &mut found, &mut temps)?;
    found.sort();
    Ok((found, temps))
}

/// Removes only the exact temporary file paths captured by
/// [`refuse_other_files_and_temps`] before `unmake`, without re-scanning the
/// directory.
pub(super) fn remove_temps(temps: &[PathBuf]) -> Result<(), Error> {
    for path in temps {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Unwritable {
                    path: path.clone(),
                    source,
                });
            }
        }
    }
    Ok(())
}

/// Returns the accounted checkouts and root files for `archive` and `made`.
fn accounted_entries(archive: &Archive, made: &MadeSoFar) -> Accounted {
    let workspace = archive.workspace();
    let started = made.clones;
    let mut accounted = Accounted {
        whole: Vec::new(),
        files: Vec::new(),
    };
    for checkout in workspace.checkouts.iter().take(started) {
        accounted.whole.push(checkout.path.clone());
        accounted
            .whole
            .extend(beside(&checkout.path, crate::workspaces::ASIDE_SUFFIX));
    }
    if made.agents {
        accounted.files.push(workspace.agents_file());
    }
    if made.manifest {
        accounted.files.push(workspace.manifest_file());
    }
    if made.marker {
        accounted.files.push(archive.path.join(MARKER_FILE));
    }
    accounted
}

/// Adds each entry of `dir` that `accounted` does not account for to
/// `found`, as `prefix` followed by its name.
fn find_other_files(
    dir: &Path,
    prefix: &str,
    accounted: &Accounted,
    found: &mut Vec<String>,
    temps: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    let unreadable = |source| Error::StateUnreadable {
        path: dir.to_path_buf(),
        source,
    };
    for entry in store::entries_if_present(dir).map_err(unreadable)? {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let shown = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if accounted.files.contains(&path) {
            continue;
        }
        // A checkout is a directory that the run made. Anything else at its
        // path, such as a regular file or a link, is the person's.
        let directory = || std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir());
        if accounted.whole.contains(&path) {
            if !directory() {
                found.push(shown);
            }
            continue;
        }
        let half_written =
            store::temp_of(&name).any(|target| accounted.files.contains(&dir.join(target)));
        if half_written {
            temps.push(path);
        } else {
            found.push(shown);
        }
    }
    Ok(())
}
