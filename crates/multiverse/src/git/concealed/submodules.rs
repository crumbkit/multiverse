//! Reads a checkout and each submodule inside it for work that `git status`
//! does not show.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::git_dir;
use super::index::{GITLINK, IndexEntry, accounted, hidden, index, walk};
use super::unseen::{odd_names, unseen_folders};
use crate::backend::{Backend as _, Hidden, Operation, Paused, SubmoduleWork, Unread};
use crate::error::Error;
use crate::git::Git;
use crate::git::unpushed::unpushed_in;
use crate::host::Host;
use crate::overlap::{both, each_inside};

/// The operation that each file or directory of a git directory says
/// stands paused. A cherry-pick or a revert of one commit writes its own
/// file beside `sequencer`, so the sequence counts only without one.
const PAUSED: [(&str, Operation); 7] = [
    ("rebase-merge", Operation::Rebase),
    ("rebase-apply", Operation::Rebase),
    ("MERGE_HEAD", Operation::Merge),
    ("CHERRY_PICK_HEAD", Operation::CherryPick),
    ("REVERT_HEAD", Operation::Revert),
    ("sequencer", Operation::Sequence),
    ("BISECT_LOG", Operation::Bisect),
];

/// Returns the operations that stand paused in the git directory `dir`,
/// each once.
fn paused_in(dir: &Path) -> Vec<Operation> {
    let mut found: Vec<Operation> = Vec::new();
    for (marker, operation) in PAUSED {
        if fs::symlink_metadata(dir.join(marker)).is_ok() && !found.contains(&operation) {
            found.push(operation);
        }
    }
    let single = found.contains(&Operation::CherryPick) || found.contains(&Operation::Revert);
    if single {
        found.retain(|operation| *operation != Operation::Sequence);
    }
    found
}

/// What the reading of a checkout and its submodules needs to know.
pub(super) struct Reading<'a> {
    /// The host whose references copy what `origin` holds.
    pub(super) host: &'a Host,
    /// Each git directory, without symbolic links, whose commits
    /// [`Backend::unpushed_commits`](crate::backend::Backend::unpushed_commits)
    /// counts for the checkout.
    pub(super) counted: BTreeSet<PathBuf>,
}

/// What the walk over a checkout and its submodules found.
#[derive(Default)]
pub(super) struct Found {
    /// The work of each initialised submodule.
    pub(super) submodules: Vec<SubmoduleWork>,
    /// Each file that git does not account for.
    pub(super) unlisted: Vec<String>,
    /// Each paused operation.
    pub(super) paused: Vec<Paused>,
    /// Each file with an edit that an index hides.
    pub(super) hidden: Vec<Hidden>,
    /// The git directory of the checkout and of each initialised submodule.
    pub(super) dirs: BTreeSet<PathBuf>,
    /// Each submodule that mxv cannot read.
    pub(super) unread: Vec<Unread>,
    /// Each folder of [`unseen_folders`].
    pub(super) folders: Vec<String>,
}

impl Found {
    /// Adds what the walk over a submodule found.
    fn add(&mut self, inner: Self) {
        self.submodules.extend(inner.submodules);
        self.unlisted.extend(inner.unlisted);
        self.paused.extend(inner.paused);
        self.hidden.extend(inner.hidden);
        self.dirs.extend(inner.dirs);
        self.unread.extend(inner.unread);
        self.folders.extend(inner.folders);
    }
}

/// One submodule that the walk enters.
pub(super) struct Initialised<'a> {
    /// Its path in the checkout around it.
    pub(super) path: &'a str,
    /// Its folder.
    pub(super) folder: PathBuf,
    /// Its git directory.
    dir: PathBuf,
}

/// Reports whether a part of `path`, below the checkout at `checkout`, is a
/// symbolic link.
fn through_link(checkout: &Path, path: &str) -> bool {
    let mut at = checkout.to_path_buf();
    Path::new(path).components().any(|part| {
        at.push(part);
        at.is_symlink()
    })
}

/// Returns each submodule that `entries`, the index of the checkout at
/// `checkout` with the git directory `dir`, names and that is initialised:
/// git finds a repository of its own in the submodule's folder. In any other
/// folder, git would answer for the checkout around it. A folder behind a
/// symbolic link is not the submodule's, so the walk reports the link.
fn initialised<'a>(
    checkout: &Path,
    dir: &Path,
    entries: &'a [IndexEntry],
) -> Result<Vec<Initialised<'a>>, Error> {
    // A conflict gives one submodule several entries.
    let paths: BTreeSet<&str> = entries
        .iter()
        .filter(|entry| entry.mode == GITLINK)
        .map(|entry| entry.path.as_str())
        .filter(|path| fs::symlink_metadata(checkout.join(path).join(".git")).is_ok())
        .filter(|path| !through_link(checkout, path))
        .collect();
    let paths: Vec<&str> = paths.into_iter().collect();
    let mut found = each_inside(&paths, &|path: &&'a str| {
        let folder = checkout.join(path);
        let dir = git_dir(&folder)?;
        Ok::<_, Error>(Initialised { path, folder, dir })
    })?;
    found.retain(|submodule| submodule.dir != dir);
    Ok(found)
}

/// Returns what the checkout at `checkout`, whose git directory is `dir`,
/// does not show, and the work of each initialised submodule and of the
/// submodules inside it. `prefix` is the checkout's path below the top
/// checkout. Past [`Unread::MOST_SUBMODULES`] levels mxv reads no further
/// submodule, so the walk reports every file below one as unlisted.
pub(super) fn read_checkout(
    checkout: &Path,
    dir: &Path,
    prefix: &str,
    depth: usize,
    reading: &Reading<'_>,
) -> Result<Found, Error> {
    let entries = index(checkout)?;
    let mut submodules = initialised(checkout, dir, &entries)?;
    let folders = unseen_folders(checkout, &entries, &submodules, prefix);
    let mut unread = odd_names(checkout, &entries, prefix);
    if depth > Unread::MOST_SUBMODULES {
        unread.extend(too_deep(&mut submodules, prefix, reading));
        submodules.clear();
    }
    // The files of a submodule are its own reading's, so neither waits for
    // the other.
    let (own, inner) = both(
        || own_files(checkout, &entries, &submodules, prefix),
        || {
            each_inside(&submodules, &|submodule: &Initialised<'_>| {
                read_submodule(submodule, prefix, depth, reading)
            })
        },
    );
    let mut found = own?;
    let paused = paused_in(dir).into_iter().map(|operation| Paused {
        at: prefix.to_owned(),
        operation,
    });
    found.paused.extend(paused);
    found.dirs.insert(dir.to_path_buf());
    found.folders = folders;
    found.unread = unread;
    for inner in inner? {
        found.add(inner);
    }
    Ok(found)
}

/// Takes those of `submodules` out whose commits `reading` does not count, and
/// returns them as submodules too deep to read. Their surrounding checkout is at
/// `prefix` below the top checkout.
fn too_deep(
    submodules: &mut Vec<Initialised<'_>>,
    prefix: &str,
    reading: &Reading<'_>,
) -> Vec<Unread> {
    let deep = submodules.extract_if(.., |one| !reading.counted.contains(&one.dir));
    deep.map(|one| Unread::SubmoduleDepth(format!("{prefix}{}", one.path)))
        .collect()
}

/// Adds to `found` what a removal that may discard changes needs of the checkout
/// at `checkout`, whose git directory is `dir`, and of the submodules inside it:
/// the commits that `reading` does not count, the changes of each submodule,
/// whose folders can hold a repository, and what
/// [`FindsRewritten::apart_commits`](crate::backend::FindsRewritten::apart_commits)
/// names beside them. The arguments are those of [`read_checkout`].
pub(super) fn read_commits(
    checkout: &Path,
    dir: &Path,
    prefix: &str,
    depth: usize,
    reading: &Reading<'_>,
    found: &mut Found,
) -> Result<(), Error> {
    found.dirs.insert(dir.to_path_buf());
    let entries = index(checkout)?;
    let mut submodules = initialised(checkout, dir, &entries)?;
    let folders = unseen_folders(checkout, &entries, &submodules, prefix);
    found.folders.extend(folders);
    found.unread.extend(odd_names(checkout, &entries, prefix));
    if depth > Unread::MOST_SUBMODULES {
        found
            .unread
            .extend(too_deep(&mut submodules, prefix, reading));
    }
    for submodule in submodules {
        let Initialised { path, folder, dir } = submodule;
        let path = format!("{prefix}{path}");
        read_commits(
            &folder,
            &dir,
            &format!("{path}/"),
            depth + 1,
            reading,
            found,
        )?;
        let apart = !reading.counted.contains(&dir);
        found.submodules.push(SubmoduleWork {
            path,
            changes: Git.changes(&folder)?,
            commits: if apart {
                unpushed_in(&folder, reading.host)?
            } else {
                Vec::new()
            },
            apart,
            dir: folder,
            ..SubmoduleWork::default()
        });
    }
    Ok(())
}

/// Returns the files of the checkout at `checkout`, whose index holds
/// `entries`, that git does not account for and those that the index hides,
/// without the files of `submodules`. `prefix` is the checkout's path below
/// the top checkout.
fn own_files(
    checkout: &Path,
    entries: &[IndexEntry],
    submodules: &[Initialised<'_>],
    prefix: &str,
) -> Result<Found, Error> {
    let listed = accounted(checkout, entries)?;
    let entered = submodules.iter().map(|one| one.path.to_owned()).collect();
    let mut unlisted = Vec::new();
    walk(checkout, checkout, &listed, &entered, &mut unlisted)?;
    let unlisted = unlisted.into_iter().map(|path| format!("{prefix}{path}"));
    Ok(Found {
        unlisted: unlisted.collect(),
        hidden: hidden(checkout, entries, submodules, prefix)?,
        ..Found::default()
    })
}

/// Returns the work of `submodule`, whose surrounding checkout is at `prefix`
/// below the top checkout and `depth` levels deep, and of the submodules
/// inside it.
fn read_submodule(
    submodule: &Initialised<'_>,
    prefix: &str,
    depth: usize,
    reading: &Reading<'_>,
) -> Result<Found, Error> {
    let Initialised { path, folder, dir } = submodule;
    let path = format!("{prefix}{path}");
    // The status takes about as long as the listings of the other reading, so
    // the short reads follow the status.
    let (inner, (changes, stashes, commits)) = both(
        || read_checkout(folder, dir, &format!("{path}/"), depth + 1, reading),
        || {
            (
                Git.changes(folder),
                Git.stashes(folder),
                unpushed_in(folder, reading.host),
            )
        },
    );
    let mut found = Found::default();
    found.submodules.push(SubmoduleWork {
        path: path.clone(),
        changes: changes?,
        stashes: stashes?,
        commits: commits?,
        apart: !reading.counted.contains(dir),
        dir: folder.clone(),
        gone: false,
    });
    found.add(inner?);
    Ok(found)
}
