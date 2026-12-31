//! Which repository a command may read when a caller names it by a folder that
//! lies inside a checkout of a workspace.

use std::fmt;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crumbkit::{Code, Failure};
use multiverse::{
    Backend as _, Changes, Error, Git, Head, InnerRepository, MARKER_FILE, SkipsSubmodules as _,
    in_quotes, printable,
};

use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::steps::retry_after;
use crate::verbs::store;

/// The code of a repository inside a checkout of a workspace whose repository
/// keeps no git directory for it.
pub const REPOSITORY_INSIDE_CHECKOUT: Code =
    Code::from_spelling("mxv::repository::inside_checkout");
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
    /// git finds another repository in the folder than the one that [`check`] judged.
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
            Self::Replaced { dir } => write!(
                formatter,
                "git found another repository in the folder {} than before, while mxv read it, so mxv does not read it",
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

/// A repository that [`check`] accepted.
#[derive(Debug)]
pub(crate) struct Judged {
    /// Its top directory, as git prints it.
    pub(crate) root: PathBuf,
    /// How to read it when it lies inside a checkout of a workspace.
    kept: Option<InnerRepository>,
}

impl Judged {
    /// Returns its changes.
    pub(crate) fn changes(&self) -> Result<Changes, Error> {
        match &self.kept {
            Some(kept) => kept.changes(),
            None => Git.changes(&self.root),
        }
    }

    /// Returns its changes without those of its submodules.
    pub(crate) fn changes_outside_submodules(&self) -> Result<Changes, Error> {
        match &self.kept {
            Some(kept) => kept.changes_outside_submodules(),
            None => Git.changes_outside_submodules(&self.root),
        }
    }

    /// Returns what it has checked out.
    pub(crate) fn head(&self) -> Result<Head, Error> {
        match &self.kept {
            Some(kept) => kept.head(),
            None => Git.head(&self.root),
        }
    }

    /// Fails unless `root`, the top directory that a later look at the folder `dir`
    /// found, is that of the repository that `judged` holds.
    pub(crate) fn same<'a>(
        judged: Option<&'a Self>,
        root: &Path,
        dir: &Path,
    ) -> Result<&'a Self, SourceFailure> {
        judged
            .filter(|judged| same(&judged.root, root))
            .ok_or_else(|| SourceFailure::Replaced {
                dir: dir.display().to_string(),
            })
    }
}

/// Checks the repository that git finds in `given`, a folder that the caller
/// names, before a command reads its files. Inside a checkout of a workspace, it
/// is the checkout itself, or a submodule or a linked worktree whose git
/// directory the repository of the checkout keeps. Returns the repository, so
/// that the caller reads the one that was judged, also when another one takes its
/// place. Both `given` and the top directory that git prints count, because a
/// repository can name another top directory in its configuration. Returns `None`
/// for a folder without a repository, which each command reports in words of its
/// own.
pub(crate) fn check(
    environment: &Environment,
    given: &Path,
) -> Result<Option<Judged>, crumbkit::Error> {
    let found = match Git.repository(given) {
        Ok(repository) => repository.root,
        Err(Error::NoOrigin { repository }) => repository,
        Err(_) => return Ok(None),
    };
    let (Ok(given), Ok(root)) = (given.canonicalize(), found.canonicalize()) else {
        return Ok(None);
    };
    let mut kept = None;
    for dir in [&root, &given] {
        let (checkout, problem) = outer(environment, dir);
        if let Some(checkout) = checkout {
            if same(&checkout, &root) {
                continue;
            }
            kept = Git.kept(&checkout, &root).map_err(MxvFailure::from)?;
            if kept.is_none() {
                return Err(SourceFailure::inside(dir, &checkout).into());
            }
        } else if let Some(problem) = problem
            && dir.ancestors().any(|up| {
                // Only a repository inside another one can be inside a checkout.
                up.join(".git").symlink_metadata().is_ok() && !same(up, &root)
            })
        {
            return Err(SourceFailure::OuterUnknown {
                dir: root.display().to_string(),
                problem: problem.to_string(),
            }
            .into());
        }
    }
    Ok(Some(Judged { root: found, kept }))
}

/// Returns the device and inode of the directory at `path`, which are the same
/// however a path spells it.
fn identity(path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Reports whether `one` and `other` are the same directory.
fn same(one: &Path, other: &Path) -> bool {
    identity(one).is_some_and(|one| Some(one) == identity(other))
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
