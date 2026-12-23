//! Where the checkout of a [`Repo`](super::Repo) comes from.

use std::path::PathBuf;

use crate::mirror::RepoOrigin;
use crate::repo_url::{RepoUrlError, holds_sign_in};

#[cfg(test)]
mod tests;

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
    /// A value with `://` is never a path, and a value that is not UTF-8 is
    /// read as its lossy text, so a password in either is refused. A value
    /// that is not an existing directory and has a component of the form
    /// `user:password@host` is refused too.
    ///
    /// # Errors
    ///
    /// Returns why [`RepoOrigin::parse`] refuses a value that is a URL, or
    /// the short form, that can carry a credential or reach git as an
    /// option, such as `https://someone:token@github.com/acme/app`, and
    /// [`RepoUrlError::Malformed`] for a value with `://` that names no
    /// repository, [`RepoUrlError::Character`] for one that holds a
    /// character that no origin holds, and [`RepoUrlError::UserInfo`] for a
    /// value with a component of the form `user:password@host`.
    pub fn from_argument(argument: impl Into<PathBuf>) -> Result<Self, RepoUrlError> {
        let path = argument.into();
        if path.is_dir() {
            return Ok(Self::Path(path));
        }
        if holds_sign_in(&path.to_string_lossy()) {
            return Err(RepoUrlError::UserInfo);
        }
        let Some(text) = path.to_str() else {
            // An origin is UTF-8, so a value that is not names a path,
            // unless its text shows a URL that mxv refuses.
            let lossy = path.to_string_lossy();
            return match RepoOrigin::parse(&lossy) {
                // The lossy text's replacement character is no host that a
                // person wrote, so such a value stays a path too.
                Err(RepoUrlError::Malformed | RepoUrlError::Character | RepoUrlError::Host)
                    if !lossy.contains("://") =>
                {
                    Ok(Self::Path(path))
                }
                Ok(_) => Ok(Self::Path(path)),
                Err(refusal) => Err(refusal),
            };
        };
        match RepoOrigin::parse(text) {
            Ok(origin) => Ok(Self::Origin(origin)),
            Err(RepoUrlError::Malformed | RepoUrlError::Character) if !text.contains("://") => {
                Ok(Self::Path(path))
            }
            Err(refusal) => Err(refusal),
        }
    }
}
