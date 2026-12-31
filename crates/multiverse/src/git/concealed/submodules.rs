//! Reads a checkout and each submodule inside it for work that `git status`
//! does not show.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::changes::changes;
use super::index::{IndexEntry, accounted, hidden, index, walk};
use super::known::{Initialised, Submodules, initialised};
use super::unseen::{odd_names, unseen_folders};
use crate::backend::{Files, Hidden, Operation, Paused, SubmoduleWork, Unread};
use crate::error::Error;
use crate::git::Place;
use crate::git::unpushed::{stashes, unpushed_in};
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

/// Returns what the checkout of `at`, whose git directory is `dir`,
/// does not show, and the work of each initialised submodule and of the
/// submodules inside it. `prefix` is the checkout's path below the top
/// checkout. Past [`Unread::MOST_SUBMODULES`] levels mxv reads no further
/// submodule, so the walk reports every file below one as unlisted.
pub(super) fn read_checkout(
    at: Place<'_>,
    dir: &Path,
    prefix: &str,
    depth: usize,
    reading: &Reading<'_>,
) -> Result<Found, Error> {
    let checkout = at.dir();
    let entries = index(at)?;
    let Submodules {
        known: mut submodules,
        unread: others,
    } = initialised(at, dir, &entries, prefix)?;
    let folders = unseen_folders(checkout, &entries, &submodules, prefix);
    let mut unread = odd_names(checkout, &entries, prefix);
    // mxv names an unread submodule as a whole, so it lists none of its files, but
    // those of one without a repository, because nothing else tells of them.
    let left = |(path, unread): &(&str, Unread)| {
        if matches!(unread, Unread::SubmoduleDamaged(_)) {
            format!("{path}/.git")
        } else {
            (*path).to_owned()
        }
    };
    let mut whole: BTreeSet<String> = others.iter().map(left).collect();
    unread.extend(others.into_iter().map(|(_, unread)| unread));
    if depth > Unread::MOST_SUBMODULES {
        unread.extend(too_deep(&mut submodules, prefix, reading));
        submodules.clear();
    }
    whole.extend(submodules.iter().map(|one| one.path.to_owned()));
    // The files of a submodule are its own reading's, so neither waits for
    // the other.
    let (own, inner) = both(
        || own_files(at, &entries, &submodules, &whole, prefix),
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
/// of `at`, whose git directory is `dir`, and of the submodules inside it:
/// the commits that `reading` does not count, the changes of each submodule,
/// whose folders can hold a repository, and what
/// [`FindsRewritten::apart_commits`](crate::backend::FindsRewritten::apart_commits)
/// names beside them. The arguments are those of [`read_checkout`].
pub(super) fn read_commits(
    at: Place<'_>,
    dir: &Path,
    prefix: &str,
    depth: usize,
    reading: &Reading<'_>,
    found: &mut Found,
) -> Result<(), Error> {
    let checkout = at.dir();
    found.dirs.insert(dir.to_path_buf());
    let entries = index(at)?;
    let Submodules {
        known: mut submodules,
        unread: others,
    } = initialised(at, dir, &entries, prefix)?;
    let folders = unseen_folders(checkout, &entries, &submodules, prefix);
    found.folders.extend(folders);
    found.unread.extend(odd_names(checkout, &entries, prefix));
    let others = others.into_iter().map(|(_, unread)| unread);
    found.unread.extend(others);
    if depth > Unread::MOST_SUBMODULES {
        found
            .unread
            .extend(too_deep(&mut submodules, prefix, reading));
    }
    for submodule in submodules {
        let place = submodule.place();
        let path = format!("{prefix}{}", submodule.path);
        read_commits(
            place,
            &submodule.dir,
            &format!("{path}/"),
            depth + 1,
            reading,
            found,
        )?;
        let apart = !reading.counted.contains(&submodule.dir);
        found.submodules.push(SubmoduleWork {
            path,
            changes: changes(place)?,
            commits: if apart {
                unpushed_in(place, reading.host)?
            } else {
                Vec::new()
            },
            apart,
            dir: submodule.folder.clone(),
            ..SubmoduleWork::default()
        });
    }
    Ok(())
}

/// Returns the files of the checkout of `at`, whose index holds `entries`, that
/// git does not account for and those that the index hides, without what is at or
/// below each path of `whole`, which names `submodules` and what is unread. `prefix`
/// is the checkout's path below the top checkout.
fn own_files(
    at: Place<'_>,
    entries: &[IndexEntry],
    submodules: &[Initialised<'_>],
    whole: &BTreeSet<String>,
    prefix: &str,
) -> Result<Found, Error> {
    let listed = accounted(at, entries)?;
    let mut unlisted = Vec::new();
    walk(at.dir(), at.dir(), &listed, whole, &mut unlisted)?;
    let unlisted = unlisted.into_iter().map(|path| format!("{prefix}{path}"));
    Ok(Found {
        unlisted: unlisted.collect(),
        hidden: hidden(at, entries, submodules, prefix)?,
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
    let place = submodule.place();
    let path = format!("{prefix}{path}");
    // The status takes about as long as the listings of the other reading, so
    // the short reads follow the status.
    let (inner, (changed, stashed, commits)) = both(
        || read_checkout(place, dir, &format!("{path}/"), depth + 1, reading),
        || {
            (
                changes(place),
                stashes(place),
                unpushed_in(place, reading.host),
            )
        },
    );
    let mut found = Found::default();
    found.submodules.push(SubmoduleWork {
        path: path.clone(),
        changes: changed?,
        stashes: stashed?,
        commits: commits?,
        apart: !reading.counted.contains(dir),
        dir: folder.clone(),
        files: Files::Present,
    });
    found.add(inner?);
    Ok(found)
}
