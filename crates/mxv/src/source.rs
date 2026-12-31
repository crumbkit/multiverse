//! Which repository a command may read when a caller names it by a folder that
//! lies inside a checkout of a workspace.

use std::fmt;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crumbkit::{Code, Failure};
use multiverse::{
    Backend as _, Changes, Error, Git, GitRemote, Head, InnerRepository, MARKER_FILE, in_quotes,
    phase_state, printable,
};

use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::steps::retry_after;
use crate::verbs::store;

/// The code of a repository inside a checkout of a workspace whose repository
/// keeps no git directory for it.
pub const REPOSITORY_INSIDE_CHECKOUT: Code =
    Code::from_spelling("mxv::repository::inside_checkout");
/// The code of a repository in the directory where phase keeps its state.
pub const REPOSITORY_INSIDE_STATE: Code = Code::from_spelling("mxv::repository::inside_state");
/// The code of a repository that was replaced while a command read it.
pub const REPOSITORY_REPLACED: Code = Code::from_spelling("mxv::repository::replaced");
/// The code of a repository inside another one, when mxv cannot tell whether a
/// workspace holds them.
pub const REPOSITORY_OUTER_UNKNOWN: Code = Code::from_spelling("mxv::repository::outer_unknown");

/// Why a command does not read the repository that a caller names by its folder.
#[derive(Debug, Failure)]
pub(crate) enum SourceFailure {
    /// The folder lies inside a checkout of a workspace, and the repository of that
    /// checkout keeps no git directory for the repository that git finds there.
    #[failure(
        code = REPOSITORY_INSIDE_CHECKOUT,
        hint = "clone the repository outside the workspace, and name that clone",
        field(dir = dir),
        field(checkout = checkout)
    )]
    InsideCheckout {
        /// The folder inside the checkout.
        dir: String,
        /// The checkout's top directory.
        checkout: String,
    },
    /// The repository lies in the directory where phase keeps its state.
    #[failure(
        code = REPOSITORY_INSIDE_STATE,
        hint = "clone the repository into a folder of your own, and name that clone",
        field(dir = dir)
    )]
    InsideState {
        /// The folder, without symbolic links.
        dir: String,
    },
    /// The folder is another one than when [`check`] judged it.
    #[failure(
        code = REPOSITORY_REPLACED,
        recovery = retry_after("find out what changes the folder that this error names"),
        field(dir = dir)
    )]
    Replaced {
        /// The folder.
        dir: String,
    },
    /// The repository lies inside another one, and mxv cannot read every record
    /// of a workspace.
    #[failure(
        code = REPOSITORY_OUTER_UNKNOWN,
        recovery = retry_after("repair what the cause names"),
        field(dir = dir),
        causes = vec![printable(problem).to_string()]
    )]
    OuterUnknown {
        /// The repository's top directory.
        dir: String,
        /// Why mxv cannot read the records.
        problem: String,
    },
}

impl SourceFailure {
    /// Returns the refusal of `dir`, a folder inside `checkout`.
    pub(crate) fn inside(dir: &Path, checkout: &Path) -> Self {
        Self::InsideCheckout {
            dir: dir.display().to_string(),
            checkout: checkout.display().to_string(),
        }
    }
}

impl fmt::Display for SourceFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsideCheckout { dir, checkout } => write!(
                formatter,
                "the folder {} lies inside the checkout {} of a workspace, and git finds a repository there for which that checkout keeps no git directory, so mxv does not read it",
                in_quotes(dir),
                in_quotes(checkout)
            ),
            Self::InsideState { dir } => write!(
                formatter,
                "the folder {} lies where mxv keeps the files of running processes, so mxv does not read a repository there",
                in_quotes(dir)
            ),
            Self::Replaced { dir } => write!(
                formatter,
                "the folder {} was replaced by another one while mxv read it, so mxv stopped",
                in_quotes(dir)
            ),
            Self::OuterUnknown { dir, .. } => write!(
                formatter,
                "the repository {} lies inside another one, and mxv cannot tell whether that one is a checkout of a workspace, so it does not read it",
                in_quotes(dir)
            ),
        }
    }
}

impl std::error::Error for SourceFailure {}

/// A repository that [`check`] accepted. A submodule or a linked worktree is read
/// through the git directory that the check found. For a checkout, and for a repository
/// outside every checkout, git finds the git directory from `root` at each reading.
#[derive(Debug)]
pub(crate) struct Judged {
    /// Its top directory, without symbolic links.
    pub(crate) root: PathBuf,
    /// The device and inode of that directory at the check.
    at: (u64, u64),
    /// How to read it when it lies inside a checkout of a workspace.
    pub(crate) inner: Option<InnerRepository>,
}

impl Judged {
    /// Returns the URL of its `origin`.
    pub(crate) fn origin_url(&self) -> Result<GitRemote, Error> {
        match &self.inner {
            Some(inner) => inner.origin_url(),
            None => Git.origin_url(&self.root),
        }
    }

    /// Returns its changes.
    pub(crate) fn changes(&self) -> Result<Changes, Error> {
        match &self.inner {
            Some(inner) => inner.changes(),
            None => Git.changes(&self.root),
        }
    }

    /// Returns what it has checked out.
    pub(crate) fn head(&self) -> Result<Head, Error> {
        match &self.inner {
            Some(inner) => inner.head(),
            None => Git.head(&self.root),
        }
    }

    /// Fails unless its top directory is the directory that it was at the check.
    pub(crate) fn same(&self) -> Result<(), crumbkit::Error> {
        let now = identity(&self.root).ok_or_else(|| missing(&self.root));
        in_place(&self.root, now.map(|now| now == self.at))
    }
}

/// Fails unless `is_in_place` says that the folder `dir` is the one that it was.
pub(crate) fn in_place(
    dir: &Path,
    is_in_place: Result<bool, Error>,
) -> Result<(), crumbkit::Error> {
    if is_in_place.map_err(MxvFailure::from)? {
        return Ok(());
    }
    let dir = dir.display().to_string();
    Err(SourceFailure::Replaced { dir }.into())
}

/// Returns the failure of a folder `path` that holds no repository.
fn missing(path: &Path) -> Error {
    Error::RepositoryNotFound {
        path: path.to_path_buf(),
    }
}

/// Checks the repository that git finds in `given`, a folder that the caller names,
/// before a command reads its files. Inside a checkout of a workspace, it is the
/// checkout itself, or a submodule or a linked worktree whose git directory the
/// repository of the checkout keeps. Both `given` and the top directory that git
/// prints count, because a repository can name another top directory in its
/// configuration.
///
/// The result says where to read the repository. It names a checkout by the path that
/// the workspace gives it, and holds the git directory of the other two, so the caller
/// looks at `given` no second time. For a folder without a repository it is git's
/// error, with which the caller can fail.
pub(crate) fn check(
    environment: &Environment,
    given: &Path,
) -> Result<Result<Judged, Error>, crumbkit::Error> {
    let found = match Git.repository(given) {
        Ok(repository) => repository.root,
        Err(Error::NoOrigin { repository }) => repository,
        Err(error) => return Ok(Err(error)),
    };
    let (Ok(given), Ok(found)) = (given.canonicalize(), found.canonicalize()) else {
        return Ok(Err(missing(given)));
    };
    // From here on this identity is the repository, whatever the path leads to.
    let Some(at) = identity(&found) else {
        return Ok(Err(missing(&found)));
    };
    let mut judged = Judged {
        root: found.clone(),
        at,
        inner: None,
    };
    for dir in [&found, &given] {
        if in_state(environment, dir) {
            let dir = dir.display().to_string();
            return Err(SourceFailure::InsideState { dir }.into());
        }
        let (checkout, problem) = outer(environment, dir);
        if let Some(checkout) = checkout {
            if identity(&checkout) == Some(at) {
                judged.root = checkout;
                continue;
            }
            let inner = Git.kept(&checkout, &found).map_err(MxvFailure::from)?;
            let Some(inner) = inner else {
                return Err(SourceFailure::inside(dir, &checkout).into());
            };
            inner.folder().clone_into(&mut judged.root);
            judged.inner = Some(inner);
        } else if let Some(problem) = problem
            && dir.ancestors().any(|up| {
                // Only a repository inside another one can be inside a checkout.
                up.join(".git").symlink_metadata().is_ok() && identity(up) != Some(at)
            })
        {
            return Err(SourceFailure::OuterUnknown {
                dir: found.display().to_string(),
                problem: problem.to_string(),
            }
            .into());
        }
    }
    Ok(Ok(judged))
}

/// Reports whether `dir`, a path without symbolic links, lies in the directory where
/// phase keeps its state.
fn in_state(environment: &Environment, dir: &Path) -> bool {
    let state = environment.state().ok().map(|state| phase_state(&state));
    let state = state.and_then(|state| identity(&state));
    state.is_some() && dir.ancestors().any(|up| identity(up) == state)
}

/// Returns the device and inode of the directory at `path`, which are the same
/// however a path spells it.
fn identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Returns the checkout of a workspace that `dir`, a path without symbolic links, is
/// or lies in. The marker in a workspace's directory says so, and otherwise a record.
/// Beside it is why mxv cannot read a record, which can name another checkout.
fn outer(environment: &Environment, dir: &Path) -> (Option<PathBuf>, Option<MxvFailure>) {
    let above = dir.ancestors().zip(dir.ancestors().skip(1));
    let marked = above.filter(|(_, up)| {
        let marker = up.join(MARKER_FILE).symlink_metadata();
        marker.is_ok_and(|metadata| metadata.is_file())
    });
    // A file of that name inside a checkout marks no workspace, so the last one counts.
    if let Some((checkout, _)) = marked.last() {
        return (Some(checkout.to_path_buf()), None);
    }
    let records = store(environment).and_then(|store| store.list().map_err(MxvFailure::from));
    let records = match records {
        Ok(records) => records,
        Err(problem) => return (None, Some(problem)),
    };
    let checkouts = records.workspaces.iter().flat_map(|one| &one.checkouts);
    let known: Vec<_> = checkouts
        .filter_map(|checkout| identity(&checkout.path))
        .collect();
    let holds = |up: &&Path| identity(up).is_some_and(|up| known.contains(&up));
    let checkout = dir.ancestors().filter(holds).last();
    let problem = records.problems.into_iter().next().map(MxvFailure::from);
    (checkout.map(Path::to_path_buf), problem)
}
