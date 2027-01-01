//! Finds the commits and stashes that only a checkout holds.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::concealed::MOST_GIT_FILE;
use super::modules::git_dirs;
use super::origin_holds::OriginHolds;
use super::{
    LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, Reads, detached, lines, run, run_ok, trimmed,
};
use crate::backend::{Files, HeldBy, HeldCommit, HeldCommits, SubmoduleWork};
use crate::error::Error;
use crate::host::Host;
use crate::overlap::each_inside;
use crate::store;

pub(super) fn unpushed_commits(checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
    let clone = OriginHolds::of(checkout, host)?;
    // Each git directory is a repository of its own, and its reads write
    // nothing.
    let unpushed = each_inside(&git_dirs(checkout)?, &|dir: &PathBuf| {
        if dir == checkout {
            unpushed_from(Reads::found_from(dir), &clone)
        } else {
            unpushed_in(dir, host)
        }
    })?;
    Ok(unpushed.into_iter().flatten().collect())
}

/// What of a repository copies commits that a remote holds.
#[derive(Clone, Copy)]
pub(super) enum Upstream<'a> {
    /// What `origin` holds.
    Origin(&'a OriginHolds),
    /// The branches of each of these remotes.
    Remotes(&'a [String]),
}

impl Upstream<'_> {
    /// Adds to `args`, those of a git command that lists commits, the arguments
    /// that name what the remote holds, and returns the standard input of the
    /// command. The input names each object of the mirror after `sign`: `^` for
    /// a list without the commits of the mirror, and nothing for a list of them.
    /// git fails for an id that the repository cannot find.
    pub(super) fn name_in(self, args: &mut Vec<String>, sign: &str) -> Option<Vec<u8>> {
        match self {
            Self::Origin(origin) => {
                args.extend(origin.references());
                let ids = origin.ids(sign)?;
                args.push("--stdin".to_owned());
                Some(ids)
            }
            Self::Remotes(names) => {
                args.extend(names.iter().map(|name| format!("--remotes={name}")));
                None
            }
        }
    }

    /// Returns the start of the name of each reference that copies what a remote
    /// holds, so it adds no commit of its own: git's copies of remote branches
    /// in `refs/prefetch`, a pull request that was fetched under its own name,
    /// and for `origin` a remote branch and an earlier mxv's copies. A repository
    /// that git does not track can keep the branches of a remote that is gone,
    /// and those are its own.
    fn copies(self) -> Vec<String> {
        let mut copies = Vec::new();
        match self {
            Self::Origin(origin) => {
                copies.extend(["refs/remotes/", origin.namespace()].map(str::to_owned));
            }
            Self::Remotes([]) => return copies,
            Self::Remotes(_) => {}
        }
        let fetched = ["refs/prefetch/", "refs/pull/", "refs/merge-requests/"];
        copies.extend(fetched.map(str::to_owned));
        copies
    }
}

/// Adds to `args`, those of a git command that lists commits, the ones that make
/// it list those that any reference, `HEAD` or the `HEAD` of a linked worktree reaches,
/// and that nothing of what `upstream` holds does, and returns the standard
/// input of the command. A reference that copies what a remote holds adds none,
/// and a stash has its own report.
fn only_here(upstream: Upstream<'_>, args: &mut Vec<String>) -> Option<Vec<u8>> {
    let copies = upstream.copies();
    args.extend(copies.iter().map(|copies| format!("--exclude={copies}*")));
    args.extend(["--exclude=refs/stash", "--all", "--not"].map(str::to_owned));
    let input = upstream.name_in(args, "^");
    args.push("--".to_owned());
    input
}

/// Returns the commits that only the repository of `at` holds, which shares no
/// mirror, as [`unpushed_from`] does.
pub(super) fn unpushed_in<'a>(at: impl Into<Place<'a>>, host: &Host) -> Result<Vec<String>, Error> {
    unpushed_from(Reads::at(at), &OriginHolds::without_mirror(host))
}

/// Returns the commits that the repository of `reads` holds and `origin` does
/// not: those of [`only_here`], and those that only the reflog of a detached
/// `HEAD` holds. It writes nothing.
fn unpushed_from(reads: Reads<'_>, origin: &OriginHolds) -> Result<Vec<String>, Error> {
    let upstream = Upstream::Origin(origin);
    // `HEAD` is named, so that git fails when it cannot read it.
    let mut args = ["rev-list", "HEAD"].map(str::to_owned).to_vec();
    let input = only_here(upstream, &mut args);
    let held = lines(&reads.run_fed_ok(&args, input, "rev-list")?);
    let mut unpushed = detached::detached_commits(reads, upstream)?;
    unpushed.retain(|commit| !held.contains(commit));
    unpushed.extend(held);
    Ok(unpushed)
}

/// Returns each commit of [`only_here`] of the repository of `reads`, with the
/// first reference that reaches it.
pub(super) fn held_by_references(
    reads: Reads<'_>,
    upstream: Upstream<'_>,
) -> Result<Vec<HeldCommit>, Error> {
    let mut args = ["log", "--no-show-signature", "--format=%H %S"]
        .map(str::to_owned)
        .to_vec();
    let input = only_here(upstream, &mut args);
    let listed = reads.run_fed(&args, input, "log", MOST_LISTING_BYTES)?;
    let listed = listed.ok("log", reads.dir())?;
    let commits = listed.lines().filter_map(|line| line.split_once(' '));
    Ok(commits
        .map(|(commit, holder)| HeldCommit {
            commit: commit.to_owned(),
            holder: Some(holder.to_owned()),
        })
        .collect())
}

/// Returns each commit of [`unpushed_from`] for the repository at `dir`, with
/// the first reference that reaches it.
fn held_in(dir: &Path, origin: &OriginHolds) -> Result<Vec<HeldCommit>, Error> {
    let reads = Reads::found_from(dir);
    let listed = held_by_references(reads, Upstream::Origin(origin))?;
    let holders: HashMap<String, Option<String>> = listed
        .into_iter()
        .map(|held| (held.commit, held.holder))
        .collect();
    let unpushed = unpushed_from(reads, origin)?.into_iter();
    Ok(unpushed
        .map(|commit| HeldCommit {
            holder: holders.get(&commit).cloned().flatten(),
            commit,
        })
        .collect())
}

/// Returns `origin` when the repository at `dir` has a remote of that name.
fn origin_of(dir: &Path) -> Result<Option<String>, Error> {
    let remotes = lines(&run_ok(dir, ["remote"], "remote", LOCAL_DEADLINE)?);
    Ok(remotes.into_iter().find(|name| name == "origin"))
}

/// Returns what the folder of the submodule whose git directory is `dir` holds,
/// and the folder, relative to the checkout at `clone`, or `None` when the files
/// are gone. Git writes the folder into the submodule's own configuration.
pub(super) fn folder_of(clone: &Path, dir: &Path) -> Result<(Files, Option<PathBuf>), Error> {
    const GONE: (Files, Option<PathBuf>) = (Files::Gone, None);
    let read = ["config", "--get", "core.worktree"];
    let found = run(dir, read, "config", LOCAL_DEADLINE)?;
    if !found.status.success() {
        return Ok(GONE);
    }
    let folder = dir.join(trimmed(&found.stdout));
    let Some(files) = files_in(&folder, dir) else {
        return Ok(GONE);
    };
    let (Ok(folder), Ok(clone)) = (folder.canonicalize(), clone.canonicalize()) else {
        return Ok(GONE);
    };
    Ok(folder
        .strip_prefix(&clone)
        .map_or(GONE, |folder| (files, Some(folder.to_path_buf()))))
}

/// Returns what `folder` holds, the one that the submodule with the git
/// directory `dir` names, or `None` when it holds no repository. It reads the
/// `.git` entry there without git.
fn files_in(folder: &Path, dir: &Path) -> Option<Files> {
    let entry = folder.join(".git");
    let named = if entry.is_dir() {
        entry
    } else {
        let text = String::from_utf8(store::read_regular(&entry, MOST_GIT_FILE)?).ok()?;
        folder.join(
            text.strip_prefix("gitdir: ")?
                .trim_end_matches(['\n', '\r']),
        )
    };
    let (found, dir) = (named.canonicalize().ok()?, dir.canonicalize().ok()?);
    // A linked worktree of the submodule shares its commits and its remotes.
    if found == dir || found.starts_with(dir.join("worktrees")) {
        return Some(Files::Present);
    }
    found.join("HEAD").is_file().then_some(Files::Replaced)
}

/// Returns the directory in which a reader runs git for the submodule with the
/// git directory `dir`: `folder` when it holds the submodule's own files, and
/// otherwise `dir`.
pub(super) fn answers_in(files: Files, folder: Option<PathBuf>, dir: &Path) -> PathBuf {
    folder
        .filter(|_| files == Files::Present)
        .unwrap_or_else(|| dir.to_path_buf())
}

/// Returns the commits of the clone at `clone`, when given, of each submodule
/// whose git directory it keeps, and of each of `apart`, without those that
/// hold none.
pub(super) fn held_commits(
    clone: Option<&Path>,
    apart: &[SubmoduleWork],
    host: &Host,
) -> Result<Vec<HeldCommits>, Error> {
    let mut held = Vec::new();
    let alone = OriginHolds::without_mirror(host);
    if let Some(clone) = clone {
        let origin = OriginHolds::of(clone, host)?;
        let modules = clone.join(".git").join("modules");
        for dir in git_dirs(clone)? {
            let commits = held_in(&dir, if dir == clone { &origin } else { &alone })?;
            if commits.is_empty() {
                continue;
            }
            let remote = origin_of(&dir)?;
            let Ok(name) = dir.strip_prefix(&modules) else {
                held.push(HeldCommits {
                    by: HeldBy::Checkout,
                    path: String::new(),
                    files: Files::Present,
                    dir,
                    commits,
                    remote,
                });
                continue;
            };
            let (files, folder) = folder_of(clone, &dir)?;
            held.push(HeldCommits {
                by: HeldBy::Submodule,
                path: folder.as_deref().unwrap_or(name).display().to_string(),
                files,
                dir: answers_in(files, folder.map(|folder| clone.join(folder)), &dir),
                commits,
                remote,
            });
        }
    }
    for work in apart {
        held.push(HeldCommits {
            by: HeldBy::Submodule,
            path: work.path.clone(),
            files: work.files,
            dir: work.dir.clone(),
            commits: held_in(&work.dir, &alone)?,
            remote: origin_of(&work.dir)?,
        });
    }
    Ok(held)
}

/// Returns the commit that `refs/stash` of the repository of `at` names,
/// or `None` when that reference does not exist.
pub(super) fn stash_tip<'a>(at: impl Into<Place<'a>>) -> Result<Option<String>, Error> {
    let at = at.into();
    const OPERATION: &str = "for-each-ref";
    let args = [OPERATION, "--format=%(objectname)", "refs/stash"];
    let found = Reads::at(at).run(&args, OPERATION)?;
    // git leaves out a reference that it cannot read, with a warning alone. A
    // trace that the caller asked for names the reference too.
    let unread = found.stderr.lines().any(|line| {
        let warns = ["warning: ", "error: "]
            .iter()
            .any(|word| line.starts_with(word));
        warns && line.contains("refs/stash")
    });
    if !found.status.success() || unread {
        return Err(found.failure(OPERATION, at.dir()));
    }
    Ok(Some(trimmed(&found.stdout)).filter(|commit| !commit.is_empty()))
}

pub(super) fn stashes<'a>(at: impl Into<Place<'a>>) -> Result<Vec<String>, Error> {
    let at = at.into();
    let Some(tip) = stash_tip(at)? else {
        return Ok(Vec::new());
    };
    let args = ["rev-list", "--walk-reflogs", "refs/stash", "--"];
    let listed = Reads::at(at).run_ok(&args, "rev-list")?;
    let mut stashes = lines(&listed);
    // The reflog can be gone, and the stash still names its newest entry.
    if !stashes.contains(&tip) {
        stashes.insert(0, tip);
    }
    Ok(stashes)
}
