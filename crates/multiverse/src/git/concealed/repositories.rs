//! The commits of the repositories inside a checkout that git does not track.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::addresses::{MOST_GIT_FILE, Place, lasting_remotes};
use super::canonical;
use crate::backend::{
    Files, HeldBy, HeldCommit, HeldCommits, OwnSubmodules, Repositories, RepositorySearch, Unread,
};
use crate::disk::{self, FoundRepository};
use crate::error::Error;
use crate::git::detached::detached_commits;
use crate::git::modules::{git_dirs, module_dirs};
use crate::git::unpushed::{Upstream, answers_in, folder_of, held_by_references};
use crate::git::{Reads, trimmed};
use crate::store;

/// One repository, or one git directory of a submodule.
struct Repository<'a> {
    /// Which repository it is.
    by: HeldBy,
    /// The git directory with its references, without symbolic links.
    dir: &'a Path,
    /// Its path, relative to the checkout, as a reader sees it.
    path: String,
    /// The directory in which a reader runs git for it.
    folder: PathBuf,
    /// What its folder holds.
    files: Files,
}

/// Returns the repositories of
/// [`FindsRewritten::untracked_repositories`](crate::backend::FindsRewritten::untracked_repositories).
pub(in crate::git) fn untracked_repositories(
    search: RepositorySearch<'_>,
) -> Result<Repositories, Error> {
    let mut all = Repositories::default();
    let own = own_git_dir(search)?;
    if search.folders.is_empty() && own.is_none() {
        return Ok(all);
    }
    let found = disk::repositories(search.checkout, search.folders, search.skip);
    all.unread.extend(found.unread);
    if found.repositories.is_empty() && own.is_none() {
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
    if let Some(own) = own {
        reading.add_own(&own);
    }
    for repository in &found.repositories {
        reading.add(repository);
    }
    reading.add_gone();
    Ok(reading.all)
}

/// Returns the git directory of the checkout of `search`, when the search counts
/// the submodules that it keeps, or `None` otherwise, also when the repository
/// of a worktree knows it no more and so keeps none for it.
fn own_git_dir(search: RepositorySearch<'_>) -> Result<Option<PathBuf>, Error> {
    let repository = match search.submodules {
        OwnSubmodules::Counted => return Ok(None),
        OwnSubmodules::OfClone => return canonical(&search.checkout.join(".git")).map(Some),
        OwnSubmodules::OfWorktreeOf(repository) => repository,
    };
    let checkout = canonical(search.checkout)?;
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = Reads::found_from(repository).run_ok(&args, "rev-parse")?;
    let worktrees = printed_path(&common).join("worktrees");
    let unreadable = |source| Error::Inaccessible {
        path: worktrees.clone(),
        source,
    };
    for entry in store::read_dir(&worktrees).map_err(unreadable)? {
        let dir = entry.map_err(unreadable)?.path();
        if folder_of_worktree(&dir).is_some_and(|folder| folder == checkout) {
            return Ok(Some(dir));
        }
    }
    Ok(None)
}

/// Returns the folder, without symbolic links, of the linked worktree whose git
/// directory is `dir`, or `None` when it is gone. The file `gitdir` there names the
/// worktree's `.git` file.
pub(super) fn folder_of_worktree(dir: &Path) -> Option<PathBuf> {
    let bytes = store::read_regular(&dir.join("gitdir"), MOST_GIT_FILE)?;
    let text = String::from_utf8(bytes).ok()?;
    let file = dir.join(text.trim_end_matches(['\n', '\r']));
    file.parent()?.canonicalize().ok()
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
    /// Adds the commits of each submodule below `own`, the git directory of the
    /// checkout. When its folder is there, the submodule is named by it.
    fn add_own(&mut self, own: &Path) {
        let modules = own.join("modules");
        let Ok(dirs) = module_dirs(&modules) else {
            self.all.unread.push(Unread::Submodule);
            return;
        };
        for dir in dirs {
            let name = dir.strip_prefix(&modules).unwrap_or(&dir).to_path_buf();
            let dir = dir.canonicalize().unwrap_or(dir);
            self.seen.insert(dir.clone());
            self.read.insert(dir.clone());
            let (files, folder) = folder_of(&self.root, &dir).unwrap_or((Files::Gone, None));
            let path = folder.as_deref().unwrap_or(&name);
            self.count(&Repository {
                by: HeldBy::Submodule,
                path: path.to_string_lossy().into_owned(),
                files,
                folder: answers_in(files, folder.map(|folder| self.root.join(folder)), &dir),
                dir: &dir,
            });
        }
    }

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
            by: HeldBy::Repository,
            dir: &common,
            path: shown,
            folder: self.root.join(&found.folder),
            files: Files::Present,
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
                        by: HeldBy::Repository,
                        path: self.shown(&dir),
                        folder: dir.clone(),
                        dir: &dir,
                        files: Files::Gone,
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
        let reads = Reads::git_dir(repository.dir);
        let read = lasting_remotes(reads, &repository.folder, &self.workspace)
            .and_then(|remotes| Ok((commits(repository.dir, &remotes)?, remotes)));
        match read {
            Ok((Some(commits), remotes)) => {
                if !commits.is_empty() {
                    self.all.held.push(HeldCommits {
                        by: repository.by,
                        path: repository.path.clone(),
                        files: repository.files,
                        dir: repository.folder.clone(),
                        commits,
                        remote: remotes.into_iter().next(),
                    });
                }
            }
            Ok((None, _)) | Err(_) if repository.by == HeldBy::Submodule => {
                self.all.unread.push(Unread::Submodule);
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
pub(super) fn common_dir(git: &Path) -> Result<PathBuf, Error> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let printed = Reads::entry(git).run_ok(&args, "rev-parse")?;
    canonical(printed_path(&printed))
}

/// Returns the path that git printed as `line`, whose name can end with a line
/// break of its own.
fn printed_path(line: &str) -> &Path {
    Path::new(line.strip_suffix('\n').unwrap_or(line))
}

/// Returns each commit that the repository with the git directory `common` holds
/// and none of `remotes` does: those of its references, of its `HEAD` and of the
/// `HEAD` of each linked worktree, and those that only the reflog of a detached
/// `HEAD` holds. Returns `None` when a `HEAD` names no commit and its reflog
/// does, because git then reads no reflog of it.
fn commits(common: &Path, remotes: &[String]) -> Result<Option<Vec<HeldCommit>>, Error> {
    let upstream = Upstream::Remotes(remotes);
    let mut held = held_by_references(Reads::git_dir(common), upstream)?;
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
        let reads = Reads::git_dir(&head);
        if !names_commit(reads)? {
            let logged = fs::metadata(head.join("logs/HEAD"));
            if logged.is_ok_and(|log| log.len() > 0) {
                return Ok(None);
            }
            continue;
        }
        for commit in detached_commits(reads, upstream)? {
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

/// Reports whether the `HEAD` of the repository of `reads` names a commit. It
/// names none before the first commit of a branch. A `HEAD` that names anything
/// else is a failure.
fn names_commit(reads: Reads<'_>) -> Result<bool, Error> {
    let args = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    if reads.run(&args, "rev-parse")?.status.success() {
        return Ok(true);
    }
    let args = ["symbolic-ref", "--quiet", "HEAD"];
    let named = trimmed(&reads.run_ok(&args, "symbolic-ref")?);
    let args = ["show-ref", "--quiet", "--verify", &named];
    let born = reads.run(&args, "show-ref")?;
    // Git exits with 1 for a reference that does not exist.
    if born.status.code() == Some(1) {
        return Ok(false);
    }
    Err(born.failure("show-ref", reads.dir()))
}
