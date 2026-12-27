//! The repositories that a caller names for a workspace, and the folder that
//! the checkout of each one gets.

use std::path::{Path, PathBuf};

use super::{RepoSource, Start, Workspaces};
use crate::address::{Address, ChosenBy};
use crate::backend::{Backend, Repository};
use crate::error::Error;
use crate::lookup::checkout_prefix;
use crate::mirror::RepoOrigin;
use crate::name::WorkspaceName;
use crate::printable::in_quotes;

/// A repository that a workspace checks out, and the folder that holds its
/// checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// The person's repository, or the origin to clone from.
    pub source: RepoSource,
    /// Who named `source`. The mirror records the address of an origin that
    /// the person named, and never that of one that a committed file named.
    pub chosen_by: ChosenBy,
    /// The checkout's folder, which defaults to the repository's name.
    pub folder: Option<String>,
    /// The branch of the origin that the checkout starts on and tracks, or
    /// `None` for a new branch named after the workspace.
    pub start: Option<Start>,
    /// Whether the table of a committed file lists the origin, and the person
    /// did not name it. A dry run asks such an origin for nothing, so its
    /// checkout has an empty base.
    pub listed: bool,
}

impl Repo {
    /// Returns the repository at `path`, which the person named, checked out
    /// in a folder named after it.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::of(RepoSource::Path(path.into()), ChosenBy::Person)
    }

    /// Returns the repository at `path`, checked out in the folder
    /// `folder`.
    ///
    /// # Errors
    ///
    /// Returns why `folder` is not a folder name, as [`folder_name`]
    /// checks it.
    pub fn named(path: impl Into<PathBuf>, folder: &str) -> Result<Self, String> {
        Self::new(path).with_folder(folder)
    }

    /// Returns the repository or origin that `source` names, and that
    /// `chosen_by` chose, checked out in a folder named after it.
    #[must_use]
    pub const fn of(source: RepoSource, chosen_by: ChosenBy) -> Self {
        Self {
            source,
            chosen_by,
            folder: None,
            start: None,
            listed: false,
        }
    }

    /// Returns the repository of `origin`, which the table of a committed
    /// file lists, checked out in a folder named after it.
    #[must_use]
    pub const fn listed(origin: RepoOrigin) -> Self {
        Self {
            source: RepoSource::Origin(origin),
            chosen_by: ChosenBy::Committed,
            folder: None,
            start: None,
            listed: true,
        }
    }

    /// Returns the repository checked out on the branch of its origin that
    /// `start` names, which the checkout then tracks.
    #[must_use]
    pub fn starting_on(self, start: Start) -> Self {
        Self {
            start: Some(start),
            ..self
        }
    }

    /// Returns the repository checked out in the folder `folder`.
    ///
    /// # Errors
    ///
    /// Returns why `folder` is not a folder name, as [`folder_name`]
    /// checks it.
    pub fn with_folder(self, folder: &str) -> Result<Self, String> {
        Ok(Self {
            folder: Some(folder_name(folder)?),
            ..self
        })
    }
}

/// A repository of [`Workspaces::create_repos`] or [`Workspaces::add`]:
/// the person's repository on this machine, or an origin and its mirror.
#[derive(Clone, Debug)]
pub(super) enum Found {
    /// The person's repository.
    Repository(Repository),
    /// An origin that no repository of the person's holds.
    Origin {
        /// The origin as the person, or a committed file, named it.
        origin: Box<RepoOrigin>,
        /// The address to fetch it from.
        address: Box<Address>,
        /// Its mirror.
        mirror: PathBuf,
    },
}

impl Found {
    /// Returns the directory that a checkout of it records as its source:
    /// the repository's top-level directory, or the mirror.
    pub(super) fn source(&self) -> &Path {
        match self {
            Self::Repository(repository) => &repository.root,
            Self::Origin { mirror, .. } => mirror,
        }
    }

    /// Returns what a refusal names it by: the repository's top-level
    /// directory, or the origin as the person gave it, which holds no
    /// credential.
    pub(super) fn shown(&self) -> PathBuf {
        match self {
            Self::Repository(repository) => repository.root.clone(),
            Self::Origin { origin, .. } => PathBuf::from(origin.to_string()),
        }
    }
}

/// A repository that a workspace is about to check out, once mxv has found it
/// and chosen its folder.
#[derive(Clone, Debug)]
pub(super) struct Placed {
    /// The repository or origin.
    pub(super) found: Found,
    /// Who named it.
    pub(super) chosen_by: ChosenBy,
    /// The checkout's folder.
    pub(super) folder: String,
    /// The branch of the origin that the checkout starts on, when the caller
    /// names one.
    pub(super) start: Option<Start>,
    /// Whether a committed file lists it, as [`Repo::listed`] says.
    pub(super) listed: bool,
}

/// The names in a workspace's directory that mxv writes itself, which no
/// checkout's folder may take. File systems such as macOS's default ignore
/// case, so they are compared without it.
const RESERVED_FOLDERS: &[&str] = &[
    crate::record::AGENTS_FILE,
    crate::manifest::MANIFEST_FILE,
    crate::marker::MARKER_FILE,
];

/// Checks `text`, a folder name that the person gives a checkout, and
/// returns it. A folder name follows the rule of a workspace name: 1 to
/// [`crate::MOST_NAME_BYTES`] lowercase ASCII letters, digits, `-`, `_`
/// and `.`, starting with a letter or a digit, without `..`, and not
/// ending with `.` or `.lock`. It may not be `AGENTS.md`, `mxv.toml` or
/// `.deadband-workspace`.
///
/// # Errors
///
/// Returns why `text` is not a folder name, in a sentence.
pub fn folder_name(text: &str) -> Result<String, String> {
    WorkspaceName::try_from(text.to_owned()).map_err(|error| error.to_string())?;
    if RESERVED_FOLDERS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(text))
    {
        return Err(format!(
            "`{text}` is a file that mxv writes in the workspace's directory"
        ));
    }
    Ok(text.to_owned())
}

/// Checks that `folder`, the folder of a checkout that a workspace already
/// has, gives a prefix that can start the names of phase apps and ports,
/// which must start with an ASCII letter or digit. The prefix is
/// [`checkout_prefix`] of the folder, so `MyApp` gives `myapp` and passes,
/// while `_infra` and `.dotfiles` fail. Names that are too long once
/// prefixed fail later, when `add` reads the merged manifest.
///
/// # Errors
///
/// Returns why the prefix cannot start names, in a sentence.
pub(super) fn prefix_usable(folder: &str) -> Result<(), String> {
    let prefix = checkout_prefix(folder);
    if prefix
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
    {
        return Ok(());
    }
    Err(format!(
        "the prefix {prefix} that the folder gives does not start with a letter or a digit",
        prefix = in_quotes(&prefix)
    ))
}

/// Reports whether a checkout's folder named `folder` would take the place
/// of one of `taken`, or of a file that mxv writes in the workspace's
/// directory, on a file system that ignores case.
pub(super) fn folder_taken<'a>(folder: &str, mut taken: impl Iterator<Item = &'a str>) -> bool {
    RESERVED_FOLDERS
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(folder))
        || taken.any(|other| other.eq_ignore_ascii_case(folder))
}

impl<B: Backend> Workspaces<B> {
    /// Returns the repository or the origin and mirror that `repo` names.
    /// An origin that the person names is fetched from the URL that names it,
    /// or, for the short form, from the URL that its mirror's config records,
    /// with its SSH user name, or else over SSH. One that a committed file
    /// names is fetched from the recorded URL when there is one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] or [`Error::NoOrigin`] for a
    /// path that is not a repository with an `origin`, and
    /// [`Error::RepositoryNotFound`] for an origin when the workspaces keep
    /// no mirrors.
    pub(super) fn found(&self, repo: &Repo) -> Result<Found, Error> {
        match &repo.source {
            // A path that names nothing is shown as the person gave it, which
            // may be a URL with a password that names no origin.
            RepoSource::Path(path) => match self.backend.repository(path) {
                Ok(repository) => Ok(Found::Repository(repository)),
                Err(Error::RepositoryNotFound { path }) => Err(Error::RepositoryNotFound {
                    path: PathBuf::from(crate::mirror::redacted(&path.to_string_lossy())),
                }),
                Err(error) => Err(error),
            },
            RepoSource::Origin(origin) => self.found_origin(origin, repo.chosen_by),
        }
    }

    /// Returns `origin`, which `chosen_by` named, with its mirror and the
    /// address to fetch it from.
    fn found_origin(&self, origin: &RepoOrigin, chosen_by: ChosenBy) -> Result<Found, Error> {
        let Some(mirrors) = &self.mirrors else {
            return Err(Error::RepositoryNotFound {
                path: PathBuf::from(origin.to_string()),
            });
        };
        let mirror = mirrors.join(origin.key());
        Ok(Found::Origin {
            origin: Box::new(origin.clone()),
            address: Box::new(self.address_of(&mirror, origin, chosen_by)?),
            mirror,
        })
    }

    /// Returns the folder that the checkout of `found` gets: the one that
    /// `repo` gives, or else the repository's name or the origin's last
    /// component.
    pub(super) fn folder_of(repo: &Repo, found: &Found) -> String {
        repo.folder.clone().unwrap_or_else(|| match found {
            Found::Repository(repository) => repository.name.clone(),
            Found::Origin { origin, .. } => {
                origin.folder().unwrap_or_else(|| "repository".to_owned())
            }
        })
    }
}
