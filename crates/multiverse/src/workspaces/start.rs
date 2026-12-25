//! Which commit and branch the checkout of a new clone starts from, and
//! which mirror and origin it is made from.

use std::path::Path;

use super::repo::Found;
use super::{Mode, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::mirror::Origin;
use crate::name::WorkspaceName;
use crate::record::{self, Checkout};
use crate::repo_url::GitRemote;

/// The URL that a planned clone fetches its mirror from, and whether the
/// plan already fetched it, as it does for an origin, whose base it reads
/// from the fetched mirror.
#[derive(Clone, Debug)]
pub(super) struct Fetch {
    /// The origin's URL.
    pub(super) url: GitRemote,
    /// Whether the mirror was fetched from `url` while the plan was made.
    pub(super) done: bool,
}

/// Returns the name of the origin's branch that `base`, a remote branch
/// such as `refs/remotes/origin/main`, names.
pub(crate) fn default_branch(base: &str) -> String {
    base.strip_prefix("refs/remotes/origin/")
        .unwrap_or(base)
        .to_owned()
}

impl<B: Backend> Workspaces<B> {
    /// Returns the checkout of `found` in the folder `folder` of the
    /// workspace `name` at `path`, as a clone of the mirror of its origin
    /// below `mirrors`, and the origin's URL. The base of a repository's
    /// checkout is the default branch that the repository names. An origin
    /// has no repository to name one, so a change fetches its mirror first
    /// and reads the base from the mirror's `HEAD`, as
    /// [`Workspaces::origin_base`] does.
    pub(super) fn planned_clone(
        &self,
        name: &WorkspaceName,
        path: &Path,
        found: &Found,
        folder: &str,
        mirrors: &Path,
        mode: Mode,
    ) -> Result<(Checkout, Fetch), Error> {
        let (mirror, base, fetch) = match found {
            Found::Repository(repository) => {
                let url = self.backend.origin_url(&repository.root)?;
                let origin = Origin::of(url, &repository.root).ok_or_else(|| Error::NoOrigin {
                    repository: repository.root.clone(),
                })?;
                let base = self.backend.base(&repository.root)?;
                let fetch = Fetch {
                    url: origin.url,
                    done: false,
                };
                (mirrors.join(&origin.key), base, fetch)
            }
            Found::Origin { url, mirror, .. } => {
                let base = self.origin_base(mirror, url, mode)?;
                let fetch = Fetch {
                    url: (**url).clone(),
                    done: mode == Mode::Change,
                };
                (mirror.clone(), base, fetch)
            }
        };
        let checkout = Checkout::new(
            folder.to_owned(),
            found.source(),
            path.join(folder),
            name.to_string(),
            base,
            record::Made::clone_of(mirror),
        );
        Ok((checkout, fetch))
    }

    /// Returns the base of a checkout of the origin at `url`, such as
    /// `refs/remotes/origin/main`, from its mirror at `mirror`. A change
    /// takes the mirror's lock, makes the mirror when it does not exist,
    /// reads the branch that the origin's `HEAD` names, fetches the mirror
    /// and reads the branch back from the mirror's `HEAD`. A dry run
    /// fetches nothing: it reads the mirror's `HEAD` when the mirror holds
    /// that branch, and otherwise asks the origin with `git ls-remote`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OriginNoBranch`] when the origin's `HEAD` names no
    /// branch, and the failures of the lock, the read and the fetch.
    pub(super) fn origin_base(
        &self,
        mirror: &Path,
        url: &GitRemote,
        mode: Mode,
    ) -> Result<String, Error> {
        let no_branch = || Error::OriginNoBranch {
            origin: Box::new(url.url().clone()),
            mirror: mirror.to_path_buf(),
        };
        let default = if mode == Mode::DryRun {
            match self.backend.mirror_default(mirror)? {
                Some(default) => default,
                None => self
                    .backend
                    .remote_default(mirror, url)?
                    .ok_or_else(no_branch)?,
            }
        } else {
            let _lock = self.lock_mirror(mirror)?;
            self.backend.prepare_mirror(mirror)?;
            let named = self
                .backend
                .remote_default(mirror, url)?
                .ok_or_else(no_branch)?;
            self.backend.fetch_mirror(mirror, url, &named)?;
            self.backend.mirror_default(mirror)?.ok_or_else(no_branch)?
        };
        Ok(format!("refs/remotes/origin/{default}"))
    }
}
