//! Finding the files in a stopped restore's directory that the restore did
//! not write.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, RestoreMark, RootKind};
use crate::error::Error;
use crate::host::Host;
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
/// that the mark does not account for. A directory that the restore made
/// holds only what the run wrote, so a link or any other entry is the
/// person's, and deleting the directory would lose it or what it points to.
///
/// # Errors
///
/// Returns the refusal, [`Error::Inaccessible`] when mxv cannot tell what is
/// at the path, and [`Error::StateUnreadable`] when a directory cannot be
/// read.
pub(in crate::archive::restore) fn refuse_other_files(
    archive: &Archive,
    host: &Host,
) -> Result<(), Error> {
    let Some(RestoreMark(made)) = &archive.restoring else {
        return Ok(());
    };
    if !made.directory {
        return Ok(());
    }
    let found = if Entry::at(&archive.path)? == Entry::Link {
        OtherFiles::Link
    } else {
        let paths = other_files(archive, made, host)?;
        if paths.is_empty() {
            return Ok(());
        }
        OtherFiles::Entries(paths)
    };
    Err(Error::StoppedRestoreHoldsOtherFiles {
        name: archive.name.clone(),
        path: archive.path.clone(),
        found,
    })
}

/// What the mark of a stopped restore accounts for in the workspace's
/// directory.
struct Accounted {
    /// Each checkout that the run started, and the name that an undo that
    /// stopped partway moved it aside to. Everything inside belongs to the
    /// run.
    whole: Vec<PathBuf>,
    /// Each file or link that the run wrote at the root: `AGENTS.md`, the
    /// manifest, the marker and the archive's root files.
    files: Vec<PathBuf>,
    /// Each directory among the archive's root entries, whose own entries
    /// are checked against the archive's list.
    dirs: Vec<PathBuf>,
}

/// Returns each entry of the directory of `archive` that `made` does not
/// account for, relative to the directory and sorted. The mark accounts
/// for each checkout that the run started, `AGENTS.md`, the archive's root
/// entries and the manifest once the run marked them as written, the
/// marker once it did, and the temporary file `.<name>.<pid>.<n>.tmp` or
/// `.<name>.<pid>.tmp` that a write of one of those files leaves when it
/// stops.
fn other_files(archive: &Archive, made: &MadeSoFar, host: &Host) -> Result<Vec<String>, Error> {
    let workspace = archive.workspace().with_host(host);
    let started = made.clones.max(made.branches.len());
    let mut accounted = Accounted {
        whole: Vec::new(),
        files: Vec::new(),
        dirs: Vec::new(),
    };
    for checkout in workspace.checkouts.iter().take(started) {
        accounted.whole.push(checkout.path.clone());
        accounted
            .whole
            .extend(beside(&checkout.path, &host.aside_suffix()));
    }
    // The run marks `AGENTS.md`, the manifest and the root files as written
    // in one step, before it writes any of them.
    if made.agents {
        accounted.files.push(workspace.agents_file());
        for entry in &archive.root {
            let path = archive.path.join(&entry.path);
            match entry.kind {
                RootKind::Directory { .. } => accounted.dirs.push(path),
                RootKind::File { .. } | RootKind::Link { .. } => accounted.files.push(path),
            }
        }
    }
    if made.manifest {
        accounted.files.push(workspace.manifest_file());
    }
    if made.marker {
        accounted.files.push(archive.path.join(MARKER_FILE));
    }
    if made.host {
        accounted.whole.push(archive.path.join(host.host_dir()));
    }
    let mut found = Vec::new();
    find_other_files(&archive.path, "", &accounted, &mut found)?;
    found.sort();
    Ok(found)
}

/// Adds each entry of `dir` that `accounted` does not account for to
/// `found`, as `prefix` followed by its name, and looks inside each
/// directory of the archive's root entries.
fn find_other_files(
    dir: &Path,
    prefix: &str,
    accounted: &Accounted,
    found: &mut Vec<String>,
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
        // A checkout and a root directory entry are directories that the
        // run made. Anything else at their path, such as a regular file or
        // a link, is the person's.
        let directory = || std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir());
        if accounted.whole.contains(&path) {
            if !directory() {
                found.push(shown);
            }
            continue;
        }
        if accounted.dirs.contains(&path) {
            if directory() {
                find_other_files(&path, &shown, accounted, found)?;
            } else {
                found.push(shown);
            }
            continue;
        }
        let half_written =
            store::temp_of(&name).any(|target| accounted.files.contains(&dir.join(target)));
        if !half_written {
            found.push(shown);
        }
    }
    Ok(())
}
