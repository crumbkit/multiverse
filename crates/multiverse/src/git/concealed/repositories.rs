//! The commits of the repositories inside a checkout that git does not track.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::addresses::{Place, lasting_remotes};
use super::canonical;
use crate::backend::{HeldBy, HeldCommit, HeldCommits, Repositories, RepositorySearch, Unread};
use crate::disk::{self, FoundRepository};
use crate::error::Error;
use crate::git::detached::detached_commits;
use crate::git::modules::{git_dirs, module_dirs};
use crate::git::unpushed::{Upstream, held_by_references};
use crate::git::{LOCAL_DEADLINE, lines, run, run_ok, trimmed};
use crate::store;

/// One repository, or one git directory of a submodule whose files are gone.
struct Repository<'a> {
    /// The git directory with its references, without symbolic links.
    dir: &'a Path,
    /// Its path, relative to the checkout, as a reader sees it.
    path: String,
    /// Its folder, or its git directory when its files are gone.
    folder: PathBuf,
    /// Whether its files are gone.
    gone: bool,
}

/// Returns the repositories of
/// [`FindsRewritten::untracked_repositories`](crate::backend::FindsRewritten::untracked_repositories).
pub(in crate::git) fn untracked_repositories(
    search: RepositorySearch<'_>,
) -> Result<Repositories, Error> {
    let mut all = Repositories::default();
    if search.folders.is_empty() {
        return Ok(all);
    }
    let found = disk::repositories(search.checkout, search.folders, search.skip);
    all.unread.extend(found.unread);
    if found.repositories.is_empty() {
        return Ok(all);
    }
    let root = canonical(search.checkout)?;
    let mut reading = Reading {
        place: Place::of(&root)?,
        workspace: Place::of(search.workspace)?,
        root,
        seen: known(search)?,
        read: BTreeSet::new(),
        all,
    };
    for repository in &found.repositories {
        reading.add(repository);
    }
    reading.add_gone();
    Ok(reading.all)
}

/// Returns each git directory whose commits the caller of `search` counts: those
/// that it names, and those that the count of a clone covers.
fn known(search: RepositorySearch<'_>) -> Result<BTreeSet<PathBuf>, Error> {
    let mut known = search.known.clone();
    for dir in git_dirs(search.checkout)? {
        // The first one is the checkout, whose `.git` is a file in a worktree.
        let dir = if dir == search.checkout {
            dir.join(".git")
        } else {
            dir
        };
        known.extend(dir.canonicalize());
    }
    Ok(known)
}

/// The reading of the repositories that a search found.
struct Reading {
    /// The checkout, without symbolic links.
    root: PathBuf,
    /// The checkout.
    place: Place,
    /// The workspace.
    workspace: Place,
    /// Each git directory that is counted, by the caller or here.
    seen: BTreeSet<PathBuf>,
    /// Each git directory that was counted here.
    read: BTreeSet<PathBuf>,
    /// What the reading found.
    all: Repositories,
}

impl Reading {
    /// Adds the commits of `found`. A repository that git cannot read is added
    /// to the unread ones, also when git gives no answer in time.
    fn add(&mut self, found: &FoundRepository) {
        let shown = found.folder.to_string_lossy().into_owned();
        let Ok(common) = common_dir(&self.root.join(&found.git)) else {
            self.unread(shown);
            return;
        };
        // A linked worktree of a repository that stays loses no commit.
        if !self.place.holds(&common) || !self.seen.insert(common.clone()) {
            return;
        }
        self.read.insert(common.clone());
        self.count(&Repository {
            dir: &common,
            path: shown,
            folder: self.root.join(&found.folder),
            gone: false,
        });
    }

    /// Adds the commits of each submodule whose git directory one of the counted
    /// repositories keeps and whose files are gone.
    fn add_gone(&mut self) {
        for common in self.read.clone() {
            for below in ["modules", "worktrees"] {
                let Ok(dirs) = module_dirs(&common.join(below)) else {
                    self.unread(self.shown(&common));
                    continue;
                };
                for dir in dirs {
                    let dir = dir.canonicalize().unwrap_or(dir);
                    if !self.seen.insert(dir.clone()) {
                        continue;
                    }
                    self.count(&Repository {
                        path: self.shown(&dir),
                        folder: dir.clone(),
                        dir: &dir,
                        gone: true,
                    });
                }
            }
        }
    }

    /// Returns `path` relative to the checkout, as a reader sees it.
    fn shown(&self, path: &Path) -> String {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        relative.to_string_lossy().into_owned()
    }

    /// Adds the repository at `path` to the unread ones.
    fn unread(&mut self, path: String) {
        self.all.unread.push(Unread::Repository(path));
    }

    /// Adds the commits of `repository` that none of its remotes holds.
    fn count(&mut self, repository: &Repository<'_>) {
        let read = lasting_remotes(repository.dir, &repository.folder, &self.workspace)
            .and_then(|remotes| Ok((commits(repository.dir, &remotes)?, remotes)));
        match read {
            Ok((Some(commits), remotes)) => {
                if !commits.is_empty() {
                    self.all.held.push(HeldCommits {
                        by: HeldBy::Repository,
                        path: repository.path.clone(),
                        gone: repository.gone,
                        dir: repository.folder.clone(),
                        commits,
                        remote: remotes.into_iter().next(),
                    });
                }
            }
            Ok((None, _)) | Err(_) => self.unread(repository.path.clone()),
        }
    }
}

/// Returns the git directory with the references of the repository whose `.git`
/// entry, or bare folder, is `git`, without symbolic links. A linked worktree
/// has a git directory of its own, and its repository's holds the references.
/// Git gets the name of the entry, because it would otherwise answer for the
/// checkout around an entry that is no repository.
fn common_dir(git: &Path) -> Result<PathBuf, Error> {
    let folder = git.parent().unwrap_or(git);
    let mut named = std::ffi::OsString::from("--git-dir=");
    named.push(git);
    let printed = run_ok(
        folder,
        [
            named.as_os_str(),
            "rev-parse".as_ref(),
            "--path-format=absolute".as_ref(),
            "--git-common-dir".as_ref(),
        ],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    canonical(Path::new(&trimmed(&printed)))
}

/// Returns each commit that the repository with the git directory `common` holds
/// and none of `remotes` does: those of its references, of its `HEAD` and of the
/// `HEAD` of each linked worktree, and those that only the reflog of a detached
/// `HEAD` holds. Returns `None` when a `HEAD` names no commit and its reflog
/// does, because git then reads no reflog of it.
fn commits(common: &Path, remotes: &[String]) -> Result<Option<Vec<HeldCommit>>, Error> {
    let upstream = Upstream::Remotes(remotes);
    let mut held = held_by_references(common, upstream)?;
    let mut heads = vec![common.to_path_buf()];
    let worktrees = common.join("worktrees");
    if worktrees.is_dir() {
        let unreadable = |source| Error::Inaccessible {
            path: worktrees.clone(),
            source,
        };
        for entry in store::read_dir(&worktrees).map_err(unreadable)? {
            let path = entry.map_err(unreadable)?.path();
            if path.join("HEAD").exists() {
                heads.push(path);
            }
        }
    }
    for head in heads {
        if !names_commit(&head)? {
            let logged = fs::metadata(head.join("logs/HEAD"));
            if logged.is_ok_and(|log| log.len() > 0) {
                return Ok(None);
            }
            continue;
        }
        for commit in detached_commits(&head, upstream)? {
            if !held.iter().any(|one| one.commit == commit) {
                held.push(HeldCommit {
                    commit,
                    holder: None,
                });
            }
        }
    }
    Ok(Some(held))
}

/// Reports whether the `HEAD` in the git directory `dir` names a commit. It
/// names none before the first commit of a branch. A `HEAD` that names anything
/// else is a failure.
fn names_commit(dir: &Path) -> Result<bool, Error> {
    let verify = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    if run(dir, verify, "rev-parse", LOCAL_DEADLINE)?
        .status
        .success()
    {
        return Ok(true);
    }
    let named = run_ok(
        dir,
        ["symbolic-ref", "--quiet", "HEAD"],
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?;
    let named = lines(&named);
    let mut args = vec!["show-ref".to_owned(), "--quiet".to_owned()];
    args.push("--verify".to_owned());
    args.extend(named);
    let born = run(dir, &args, "show-ref", LOCAL_DEADLINE)?;
    if born.status.success() {
        return Err(born.failure("show-ref", dir));
    }
    Ok(false)
}
