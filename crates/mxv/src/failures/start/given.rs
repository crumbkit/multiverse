//! The `mxv new` or `mxv add` that a refused run was, for the steps that run
//! it again with another branch. A step keeps every `--repo` and every flag
//! of the caller, because one that dropped a `--dry-run` would do more than
//! the caller asked. A step that makes a workspace also has `--no-sweep`,
//! because the refused run already swept, and a sweep deletes the docker
//! volumes of merged workspaces.

use std::path::PathBuf;

use crumbkit::Call;
use multiverse::BoardMount;

use crate::cli::{NewArgs, RepoArg, StartArg};
use crate::failures::add::{self, DRY_RUN, path_value};

/// What the caller gave.
#[derive(Clone, Debug)]
pub(crate) enum Given {
    /// To `mxv new`.
    New(Box<GivenNew>),
    /// To `mxv add`.
    Add(Box<add::Given>),
}

/// One `--repo` of a step.
#[derive(Clone, Debug)]
pub(crate) struct GivenRepo {
    /// The value, or `None` when the step leaves it to the caller.
    path: Option<PathBuf>,
    /// The value of the `--as` after it.
    folder: Option<String>,
    /// The `--branch` or `--pr` after it.
    start: Option<StartArg>,
}

impl From<RepoArg> for GivenRepo {
    /// Returns the repository that the caller gave. `--repo` splits its value
    /// at each comma, so a step leaves out a value that holds one, which only
    /// a path given to `--from` can be.
    fn from(repo: RepoArg) -> Self {
        let whole = !repo.path.to_string_lossy().contains(',');
        Self {
            path: whole.then_some(repo.path),
            folder: repo.folder,
            start: repo.start,
        }
    }
}

impl From<Option<String>> for GivenRepo {
    /// Returns the origin with this short form, or, without one, a repository
    /// that the step leaves to the caller.
    fn from(short: Option<String>) -> Self {
        Self {
            path: short.map(PathBuf::from),
            folder: None,
            start: None,
        }
    }
}

impl GivenRepo {
    /// Returns the repository with the value `path`, or with one that the step
    /// leaves to the caller, and the folder and branch that the caller gave.
    /// The step leaves out a value with a comma, at which `--repo` splits.
    pub(crate) fn at(self, path: Option<PathBuf>) -> Self {
        let path = path.filter(|path| !path.to_string_lossy().contains(','));
        Self { path, ..self }
    }
}

/// What the caller gave to `mxv new`.
#[derive(Clone, Debug)]
pub(crate) struct GivenNew {
    /// The workspace's name.
    name: String,
    /// The repositories, each with its folder and its branch.
    repos: Vec<GivenRepo>,
    /// The value of `--manifest`.
    manifest: Option<PathBuf>,
    /// The values of `--board-mount`.
    board_mount: Vec<BoardMount>,
    /// Whether the caller gave `--no-clone`.
    no_clone: bool,
    /// Whether the step has `--no-sweep`: the caller gave it, or the step is
    /// no dry run.
    no_sweep: bool,
    /// Whether the caller gave `--dry-run`.
    dry_run: bool,
}

impl GivenNew {
    /// Returns what `args` gave to `mxv new` with `repos` as its
    /// repositories, in a run that is a dry run when `dry_run` is true. A
    /// `--from` names no repository by a `--repo`, so its caller gives them.
    pub(crate) fn of(args: &NewArgs, repos: Vec<GivenRepo>, dry_run: bool) -> Self {
        Self {
            name: args.name.clone(),
            repos,
            manifest: args.manifest.clone(),
            board_mount: args.board_mount.clone(),
            no_clone: args.no_clone,
            no_sweep: args.no_sweep || !dry_run,
            dry_run,
        }
    }

    /// Returns the call as it was given.
    pub(crate) fn again(&self) -> Call {
        // No repository has the place after the last, so none changes.
        self.call(self.repos.len(), |call| call)
    }

    /// Returns the call with an `--as` for the repository at `index` whose
    /// value the caller chooses.
    pub(crate) fn in_another_folder(&self, index: usize) -> Call {
        self.call(index, |call| call.arg("as"))
    }

    /// Returns the call with `branch` on the call in place of the start of
    /// the repository at `index`.
    fn call(&self, index: usize, branch: impl Fn(Call) -> Call) -> Call {
        let mut call = Call::new(&["new"]).value("name", &self.name);
        for (at, repo) in self.repos.iter().enumerate() {
            call = match &repo.path {
                Some(path) => path_value(call, "repo", path),
                None => call.arg("repo"),
            };
            if let Some(folder) = &repo.folder {
                call = call.value("as", folder);
            }
            if at == index {
                call = branch(call);
            } else if let Some(start) = &repo.start {
                call = start.on(call);
            }
        }
        if let Some(file) = &self.manifest {
            call = path_value(call, "manifest", file);
        }
        for mount in &self.board_mount {
            call = match mount.board.to_str() {
                Some(board) => call.value("board_mount", format!("{board}:{}", mount.path)),
                None => call.arg("board_mount"),
            };
        }
        for (flag, given) in [
            ("no_clone", self.no_clone),
            ("no_sweep", self.no_sweep),
            (DRY_RUN, self.dry_run),
        ] {
            if given {
                call = call.flag(flag);
            }
        }
        call
    }
}

impl Given {
    /// Returns what `args` gave to `mxv new`, in a run that is a dry run when
    /// `dry_run` is true.
    pub(crate) fn new(args: &NewArgs, dry_run: bool) -> Self {
        let repos = args.repos.repos.iter().cloned().map(GivenRepo::from);
        Self::New(Box::new(GivenNew::of(args, repos.collect(), dry_run)))
    }

    /// Returns the call with `start` for the repository at `index`, or with
    /// a new branch for it when `start` is `None`.
    pub(super) fn starting_on(&self, index: usize, start: Option<StartArg>) -> Call {
        match self {
            Self::New(given) => given.call(index, |call| match &start {
                Some(start) => start.on(call),
                None => call,
            }),
            Self::Add(given) => given.as_ref().clone().starting_on(start).again(),
        }
    }

    /// Returns the call with a `--branch` for the repository at `index` whose
    /// value the caller chooses.
    pub(super) fn with_another_branch(&self, index: usize) -> Call {
        match self {
            Self::New(given) => given.call(index, |call| call.arg("branch")),
            Self::Add(given) => given
                .as_ref()
                .clone()
                .starting_on(None)
                .again()
                .arg("branch"),
        }
    }
}
