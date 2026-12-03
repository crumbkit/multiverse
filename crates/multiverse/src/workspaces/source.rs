//! Where the checkout of a [`Repo`](super::Repo) comes from.

use std::path::PathBuf;

use crate::mirror::RepoOrigin;
use crate::repo_url::RepoUrlError;

/// Where the checkout of a [`Repo`](super::Repo) comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoSource {
    /// The person's repository, or any directory inside it.
    Path(PathBuf),
    /// An origin, which mxv fetches into its mirror and clones from, with
    /// no repository of the person's on this machine.
    Origin(RepoOrigin),
}

impl RepoSource {
    /// Returns what `argument`, a `--repo` value, names. A value that names
    /// an existing directory is a path, so no value that names a
    /// repository on this machine changes its meaning. Otherwise a URL or
    /// the short form that [`RepoOrigin::parse`] reads is an origin, and
    /// any other value is a path, which fails as one that does not exist.
    ///
    /// # Errors
    ///
    /// Returns why [`RepoOrigin::parse`] refuses a value that is a URL, or
    /// the short form, that can carry a credential or reach git as an
    /// option, such as `https://someone:token@github.com/acme/app`.
    pub fn from_argument(argument: impl Into<PathBuf>) -> Result<Self, RepoUrlError> {
        let path = argument.into();
        if path.is_dir() {
            return Ok(Self::Path(path));
        }
        match path.to_str().map(RepoOrigin::parse) {
            Some(Ok(origin)) => Ok(Self::Origin(origin)),
            Some(Err(RepoUrlError::Malformed)) | None => Ok(Self::Path(path)),
            Some(Err(refusal)) => Err(refusal),
        }
    }
}
