//! What a restore that died left, and deleting it.

use std::path::{Path, PathBuf};

use crate::archive::{Archive, Archives, RestoreMark, RootKind};
use crate::backend::Backend;
use crate::error::Error;
use crate::host::Host;
use crate::marker::MARKER_FILE;
use crate::store;
use crate::workspaces::{Entry, MadeSoFar, Workspaces, aside, delete_directory};

/// The directory and the branches that undoing a stopped restore deletes,
/// or deleted. [`Workspaces::stopped_restore`] decides it, the question of
/// a removal or a restore names it, and the undo deletes no directory and
/// no branch outside it. It leaves out what only mxv reads, such as the
/// references that keep an archived commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoppedRestore {
    /// The workspace's directory, which goes with everything in it, or
    /// `None` when the undo deletes no directory.
    pub directory: Option<PathBuf>,
    /// Each branch that the stopped restore created for a worktree and that
    /// has not moved since.
    pub branches: Vec<StoppedBranch>,
}

/// A branch that a stopped restore created in a worktree's repository.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoppedBranch {
    /// The repository that holds the branch.
    pub repository: PathBuf,
    /// The branch's name.
    pub branch: String,
    /// The number of commits on the branch that are not on its base, or
    /// `None` when the base is gone.
    pub unmerged_commits: Option<u32>,
}

impl StoppedRestore {
    /// Returns a value that names nothing.
    pub(crate) const fn nothing() -> Self {
        Self {
            directory: None,
            branches: Vec::new(),
        }
    }

    /// Reports whether this value names the directory and every branch of
    /// `other`, so a question that named this value allowed the deletion of
    /// `other`. Two branches are the same when their repository and name
    /// are, whatever their numbers of unmerged commits.
    pub(crate) fn covers(&self, other: &Self) -> bool {
        self.covers_directory(other)
            && other
                .branches
                .iter()
                .all(|branch| self.names_branch(&branch.repository, &branch.branch))
    }

    /// Reports whether this value names the directory of `other`, or
    /// `other` has none.
    pub(crate) fn covers_directory(&self, other: &Self) -> bool {
        other.directory.is_none() || self.directory == other.directory
    }

    /// Reports whether this value names the branch `branch` of `repository`.
    fn names_branch(&self, repository: &Path, branch: &str) -> bool {
        self.branches
            .iter()
            .any(|named| named.repository == repository && named.branch == branch)
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the directory and the branches that the next restore, a
    /// repair or the deletion of `archive` deletes, because a restore of it
    /// stopped. It changes nothing.
    ///
    /// The directory is set when the archive's mark says that the restore
    /// made it and something is at its path, and when the mark was written
    /// before the restore made the directory and an empty one is there. A
    /// branch is listed when the mark says that the restore created it and
    /// it still points at the archived commit. Both are empty without a
    /// mark, and while a workspace has the archive's name, because nothing
    /// is undone then.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] when the directory
    /// holds an entry that the mark does not account for, and the errors of
    /// reading the workspace's record, the directory and the branches.
    pub fn stopped_restore(&self, archive: &Archive) -> Result<StoppedRestore, Error> {
        let Some(RestoreMark(made)) = &archive.restoring else {
            return Ok(StoppedRestore::nothing());
        };
        if self.store.read(&archive.name)?.is_some() {
            return Ok(StoppedRestore::nothing());
        }
        refuse_other_files(archive, &self.host)?;
        let mut branches = Vec::new();
        for (checkout, start) in archive.checkouts.iter().zip(&made.branches) {
            let Some(start) = start else {
                continue;
            };
            let (repository, branch) = (&checkout.source, &checkout.branch);
            if self.backend.branch_tip(repository, branch)?.as_ref() == Some(start) {
                branches.push(StoppedBranch {
                    repository: repository.clone(),
                    branch: branch.clone(),
                    unmerged_commits: self.backend.unmerged_commits(
                        repository,
                        start,
                        &checkout.base,
                    )?,
                });
            }
        }
        Ok(StoppedRestore {
            directory: directory_to_delete(archive, made)?,
            branches,
        })
    }

    /// Undoes what a restore of `archive` that died made, as the mark in the
    /// record lists it, and writes the record without the mark. When the
    /// mark says the restore made the workspace's directory, it deletes the
    /// directory with everything in it, but only after it checks that the
    /// mark accounts for every entry there, as [`refuse_other_files`]
    /// says. It deletes an empty directory at the path when the mark was
    /// written before the directory, because the restore may have died
    /// between making it and writing the mark again. Each step tolerates
    /// what is already gone, so the function can run again after it stops
    /// partway.
    ///
    /// It deletes no directory and no branch that `decided` does not name,
    /// and returns the directory and the branches of `decided` that are
    /// gone. An archive without a mark has nothing to undo.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] before it deletes
    /// anything when the directory holds an entry that the mark does not
    /// account for, [`Error::Unwritable`] before it deletes anything when
    /// the undo would delete a directory that `decided` does not name, and
    /// the errors of the deletions and of writing the record. The mark stays
    /// after each of them.
    pub(crate) fn undo_stopped_restore(
        &self,
        archives: &Archives,
        archive: &mut Archive,
        decided: &StoppedRestore,
    ) -> Result<StoppedRestore, Error> {
        let Some(RestoreMark(mut made)) = archive.restoring.clone() else {
            return Ok(StoppedRestore::nothing());
        };
        refuse_other_files(archive, &self.host)?;
        let kept = |why: &str| Error::Unwritable {
            path: archive.path.clone(),
            source: std::io::Error::other(format!(
                "{why}, so the archive keeps its mark and the next restore or repair tries again"
            )),
        };
        if decided.directory.is_none() && directory_to_delete(archive, &made)?.is_some() {
            return Err(kept(
                "the directory appeared after mxv decided what to delete",
            ));
        }
        for (checkout, start) in archive.checkouts.iter().zip(&mut made.branches) {
            if !decided.names_branch(&checkout.source, &checkout.branch) {
                *start = None;
            }
        }
        made.record_not_ours = true;
        let workspace = archive.workspace().finished().with_host(&self.host);
        let mut clean = self.unmake(archive, &workspace, &made);
        if made.directory {
            // What the run left beside what the mark lists, such as a
            // half-written temporary file, goes with the directory it made,
            // and the directory is then empty for a second pass.
            delete_directory(&archive.path)?;
            if !clean {
                clean = self.unmake(archive, &workspace, &made);
            }
        } else if decided.directory.is_some() {
            let _ = std::fs::remove_dir(&archive.path);
        }
        if !clean {
            return Err(kept(
                "mxv could not delete everything that the stopped restore made",
            ));
        }
        let mut gone = decided.clone();
        if Entry::at(&archive.path)? != Entry::Absent {
            gone.directory = None;
        }
        // git deletes a branch only while it is at the archived commit, so
        // one that moved after the decision is still there.
        gone.branches.clear();
        for named in &decided.branches {
            if self
                .backend
                .branch_tip(&named.repository, &named.branch)?
                .is_none()
            {
                gone.branches.push(named.clone());
            }
        }
        archive.restoring = None;
        archives.write(archive)?;
        Ok(gone)
    }
}

/// Returns the directory of `archive` when undoing the stopped restore that
/// made what `made` lists deletes it: whatever is at the path of a directory
/// that the restore made, or an empty directory when the mark was written
/// before the restore made one.
fn directory_to_delete(archive: &Archive, made: &MadeSoFar) -> Result<Option<PathBuf>, Error> {
    let path = &archive.path;
    let deleted = match Entry::at(path)? {
        Entry::Absent => false,
        Entry::Link => made.directory,
        Entry::Present => {
            made.directory
                || store::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
        }
    };
    Ok(deleted.then(|| path.clone()))
}

/// Refuses with [`Error::StoppedRestoreHoldsOtherFiles`] when the mark of
/// `archive` says that its stopped restore made the workspace's directory
/// and the directory holds an entry that the mark does not account for. A
/// directory that the restore made holds only what the run wrote, so any
/// other entry is the person's, and deleting the directory would lose it.
///
/// # Errors
///
/// Returns the refusal, and [`Error::StateUnreadable`] when a directory
/// cannot be read.
pub(super) fn refuse_other_files(archive: &Archive, host: &Host) -> Result<(), Error> {
    let Some(RestoreMark(made)) = &archive.restoring else {
        return Ok(());
    };
    if !made.directory {
        return Ok(());
    }
    let paths = other_files(archive, made, host)?;
    if paths.is_empty() {
        return Ok(());
    }
    Err(Error::StoppedRestoreHoldsOtherFiles {
        name: archive.name.clone(),
        path: archive.path.clone(),
        paths,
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
        accounted.whole.extend(aside(&checkout.path, host));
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
    let entries = match store::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(unreadable(source)),
    };
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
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
