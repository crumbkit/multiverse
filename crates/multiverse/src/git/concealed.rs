//! What `git status` does not show about a checkout, and the size of the
//! files of its uncommitted work. `mxv archive` deletes the checkout, so it
//! reads all of this first.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{
    CHECKOUT_DEADLINE, Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, lines, module_dirs, run,
    run_keeping, run_ok, trimmed,
};
use crate::backend::{Backend, Concealed, LargeFile, Operation, Paused, SubmoduleWork};
use crate::error::Error;
use crate::host::Host;
use crate::overlap::both;

mod clone_state;
mod index;
mod rewritten;
mod unchanged;

pub(super) use clone_state::{CLONE_OPTIONS, local_names, worktree_names};
pub(super) use index::nested;
use index::{GITLINK, IndexEntry, accounted, hidden, index, walk};
pub(super) use rewritten::rewritten;

/// The most levels of nested submodules that mxv reads.
const MOST_SUBMODULE_DEPTH: usize = 8;

/// Returns the absolute path of the git directory of the checkout at `dir`,
/// which holds the state of a paused operation and the submodules' git
/// directories.
fn git_dir(dir: &Path) -> Result<PathBuf, Error> {
    let printed = run_ok(
        dir,
        ["rev-parse", "--absolute-git-dir"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(PathBuf::from(trimmed(&printed)))
}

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

/// What the walk over a checkout and its submodules found.
#[derive(Default)]
struct Found {
    /// The work of each initialised submodule.
    submodules: Vec<SubmoduleWork>,
    /// Each file that git does not account for.
    unlisted: Vec<String>,
    /// Each paused operation.
    paused: Vec<Paused>,
    /// The git directory of the checkout and of each initialised submodule.
    dirs: BTreeSet<PathBuf>,
}

/// What git answers about one checkout or submodule, for the walk over its
/// files.
struct Answers {
    /// The git directory. git answers it once for each reading of the
    /// checkout, because a person can move it while the question of an archive
    /// is open.
    dir: PathBuf,
    /// Each entry of the index.
    entries: Vec<IndexEntry>,
    /// Each name that git accounts for.
    listed: HashSet<String>,
}

impl Answers {
    /// Asks git about the checkout at `checkout`.
    fn of(checkout: &Path) -> Result<Self, Error> {
        let entries = index(checkout)?;
        let (dir, listed) = both(|| git_dir(checkout), || accounted(checkout, &entries));
        Ok(Self {
            dir: dir?,
            listed: listed?,
            entries,
        })
    }
}

/// Adds to `found` what the checkout at `checkout`, for which git gave
/// `answers`, does not show, and the work of each initialised submodule
/// and of the submodules inside it. `prefix` is the checkout's path below
/// the top checkout. Past [`MOST_SUBMODULE_DEPTH`] levels mxv reads no
/// further submodule, so the walk reports every file below one as unlisted.
fn read_checkout(
    checkout: &Path,
    answers: &Answers,
    prefix: &str,
    depth: usize,
    found: &mut Found,
    host: &Host,
) -> Result<(), Error> {
    let Answers {
        dir,
        entries,
        listed,
    } = answers;
    found
        .paused
        .extend(paused_in(dir).into_iter().map(|operation| Paused {
            at: prefix.to_owned(),
            operation,
        }));
    found.dirs.insert(dir.clone());
    let initialised: BTreeSet<String> = entries
        .iter()
        .filter(|entry| entry.mode == GITLINK && depth <= MOST_SUBMODULE_DEPTH)
        .filter(|entry| fs::symlink_metadata(checkout.join(&entry.path).join(".git")).is_ok())
        .map(|entry| entry.path.clone())
        .collect();
    let mut unlisted = Vec::new();
    walk(checkout, checkout, listed, &initialised, &mut unlisted)?;
    found
        .unlisted
        .extend(unlisted.into_iter().map(|path| format!("{prefix}{path}")));
    for submodule in &initialised {
        let dir = checkout.join(submodule);
        let path = format!("{prefix}{submodule}");
        found.submodules.push(SubmoduleWork {
            path: path.clone(),
            changes: Git.changes(&dir)?,
            stashes: Git.stashes(&dir)?,
            commits: Git.unpushed_commits(&dir, host)?,
        });
        read_checkout(
            &dir,
            &Answers::of(&dir)?,
            &format!("{path}/"),
            depth + 1,
            found,
            host,
        )?;
    }
    Ok(())
}

/// Returns the stashes and commits of each git directory below `top`, the
/// git directory of a checkout, that `read` does not name. Git keeps a
/// submodule's git directory after `git submodule deinit` takes its files.
fn orphaned(
    top: &Path,
    read: &BTreeSet<PathBuf>,
    host: &Host,
) -> Result<Vec<SubmoduleWork>, Error> {
    let modules = top.join("modules");
    let mut found = Vec::new();
    for dir in module_dirs(&modules)? {
        if read.contains(&dir) {
            continue;
        }
        let work = SubmoduleWork {
            path: dir
                .strip_prefix(&modules)
                .unwrap_or(&dir)
                .to_string_lossy()
                .into_owned(),
            stashes: Git.stashes(&dir)?,
            commits: Git.unpushed_commits(&dir, host)?,
            ..SubmoduleWork::default()
        };
        if !work.stashes.is_empty() || !work.commits.is_empty() {
            found.push(work);
        }
    }
    Ok(found)
}

/// Returns each commit in the git directory `dir` that only a reference
/// outside the branches, tags, notes and remote branches keeps, each with
/// that reference, leaving out what `HEAD` reaches, which the pin keeps. A
/// stash has its own report, and mxv's own references copy what `origin`
/// holds. `refs/prefetch` holds git's copies of remote branches.
fn kept_by_other_references(dir: &Path, host: &Host) -> Result<Vec<String>, Error> {
    let own = format!("--exclude={}*", host.ref_namespace());
    let origin = super::origin_refs(host);
    let listed = run_ok(
        dir,
        [
            "log",
            "--no-show-signature",
            "--source",
            "--format=%H (%S)",
            "--exclude=refs/heads/*",
            "--exclude=refs/tags/*",
            "--exclude=refs/notes/*",
            "--exclude=refs/remotes/*",
            "--exclude=refs/prefetch/*",
            &own,
            "--exclude=refs/stash",
            "--all",
            "--not",
            "HEAD",
            "--branches",
            "--tags",
            "--glob=refs/notes/*",
            "--remotes=origin",
            &origin,
            "--",
        ],
        "log",
        LOCAL_DEADLINE,
    )?;
    Ok(lines(&listed))
}

/// Returns what `git status` does not show about the checkout at
/// `checkout`.
pub(super) fn concealed(checkout: &Path, host: &Host) -> Result<Concealed, Error> {
    // The reads that overlap write nothing.
    let (answers, nested) = both(|| Answers::of(checkout), || nested(checkout));
    let answers = answers?;
    let top = &answers.dir;
    let mut found = Found::default();
    read_checkout(checkout, &answers, "", 0, &mut found, host)?;
    // The checkout's own other references are read by `orphans`, whose
    // commits the archive keeps, and a worktree's stay in its repository.
    // A submodule's commits live in its own git directory, which the
    // archive deletes with the checkout and cannot pin.
    let mut module_referenced = Vec::new();
    for dir in module_dirs(&top.join("modules"))? {
        module_referenced.extend(kept_by_other_references(&dir, host)?);
    }
    Ok(Concealed {
        nested: nested?,
        hidden: hidden(checkout, &answers.entries)?,
        orphaned: orphaned(top, &found.dirs, host)?,
        submodules: found.submodules,
        unlisted: found.unlisted,
        paused: found.paused,
        module_referenced,
    })
}

/// Returns the configuration that gives a commit in the checkout at
/// `checkout` an identity: nothing when git has one, or else `host`'s
/// [`Host::wip_author`], such as `mxv <mxv@localhost.invalid>`, as on a
/// machine or in a CI runner where nobody set `user.name`.
pub(super) fn identity(checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
    for variable in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if !run(checkout, ["var", variable], "var", LOCAL_DEADLINE)?
            .status
            .success()
        {
            let (name, email) = host.wip_author();
            return Ok(vec![
                "-c".to_owned(),
                format!("user.name={name}"),
                "-c".to_owned(),
                format!("user.email={email}"),
            ]);
        }
    }
    Ok(Vec::new())
}

/// Returns each path that `args`, a listing of `git ls-files` or `git diff`
/// with `-z`, prints in the checkout at `checkout`.
fn listed_paths(checkout: &Path, args: &[&str]) -> Result<Vec<String>, Error> {
    let listed = run_keeping(
        checkout,
        args,
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", checkout)?;
    Ok(listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Returns each file of the uncommitted work of the checkout at
/// `checkout` that is larger than `most` bytes: a changed or staged
/// tracked file, or an untracked file that no ignore rule matches. A file
/// that is gone holds nothing to keep, and a nested repository has its own
/// report.
pub(super) fn large_files(checkout: &Path, most: u64) -> Result<Vec<LargeFile>, Error> {
    let mut found = Vec::new();
    for (path, untracked) in uncommitted_paths(checkout)? {
        let file = checkout.join(&path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => return Err(Error::Inaccessible { path: file, source }),
        };
        if metadata.is_file() && metadata.len() > most {
            found.push(LargeFile {
                path,
                bytes: metadata.len(),
                untracked,
            });
        }
    }
    Ok(found)
}

/// Returns each changed, staged or untracked path of the checkout at
/// `checkout` that git does not ignore, in path order, with whether it is
/// untracked. A path can be gone from the disk. A repository inside the
/// checkout is left out.
fn uncommitted_paths(checkout: &Path) -> Result<Vec<(String, bool)>, Error> {
    let mut paths: BTreeMap<String, bool> = BTreeMap::new();
    for path in listed_paths(checkout, &["ls-files", "-z", "--modified"])? {
        paths.insert(path, false);
    }
    for path in listed_paths(
        checkout,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            "HEAD",
            "--",
        ],
    )? {
        paths.insert(path, false);
    }
    for path in listed_paths(
        checkout,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )? {
        paths.entry(path).or_insert(true);
    }
    paths.retain(|path, _| !path.ends_with('/'));
    Ok(paths.into_iter().collect())
}

/// Returns the path of each submodule that the index of the checkout at
/// `checkout` names.
pub(super) fn submodule_paths(checkout: &Path) -> Result<Vec<String>, Error> {
    Ok(index(checkout)?
        .into_iter()
        .filter(|entry| entry.mode == GITLINK)
        .map(|entry| entry.path)
        .collect())
}
