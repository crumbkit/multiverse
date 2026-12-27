//! Which commit and branch the checkout of a new clone starts from, and
//! which mirror and origin it is made from.

use std::path::{Path, PathBuf};

use super::repo::{Found, Placed};
use super::{Mode, StartRefusal, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::mirror::Origin;
use crate::name::WorkspaceName;
use crate::record::{self, Checkout};
use crate::repo_url::GitRemote;

/// The URL that a planned clone fetches its mirror from, and whether the
/// plan already fetched it, as it does for an origin, whose base it reads
/// from the fetched mirror, and as it does for an existing branch.
#[derive(Clone, Debug)]
pub(super) struct Fetch {
    /// The origin's URL.
    pub(super) url: GitRemote,
    /// Whether the mirror was fetched from `url` while the plan was made.
    pub(super) done: bool,
    /// Whether the checkout's branch is one of the origin's that the clone
    /// tracks, and not a new one.
    pub(super) tracks: bool,
}

/// A checkout as the plan has it, with where its clone comes from, or why
/// mxv refuses the branch that it would start on.
pub(super) type Planned = Result<(Checkout, Fetch), StartRefusal>;

/// Returns the name of the origin's branch that `base`, a remote branch
/// such as `refs/remotes/origin/main`, names.
pub(crate) fn default_branch(base: &str) -> String {
    base.strip_prefix("refs/remotes/origin/")
        .unwrap_or(base)
        .to_owned()
}

/// Returns the error of the origin at `url`, whose mirror is at `mirror`,
/// when its `HEAD` names no branch.
pub(super) fn no_branch(mirror: &Path, url: &GitRemote) -> Error {
    Error::OriginNoBranch {
        origin: Box::new(url.url().clone()),
        mirror: mirror.to_path_buf(),
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the checkout of `placed`, the repository at the place `index`
    /// of those that the caller gave, in the workspace `name` at `path`, as
    /// a clone of the mirror of its origin below `mirrors`, and the origin's
    /// URL. It returns the refusal of the branch that `placed` starts on
    /// when [`Workspaces::existing`] refuses it.
    ///
    /// The base of a repository's checkout is the default branch that the
    /// repository names. An origin has no repository to name one, so a
    /// change fetches its mirror first and reads the base from the mirror's
    /// `HEAD`, as [`Workspaces::origin_base`] does. The base stays the
    /// default branch when the checkout starts on another branch, because
    /// the fetch of a mirror points the mirror's `HEAD` at it. A dry run has
    /// no base for an origin that a committed file lists, because it asks
    /// that origin for nothing.
    pub(super) fn planned_clone(
        &self,
        (name, path): (&WorkspaceName, &Path),
        (index, placed): (usize, &Placed),
        mirrors: &Path,
        mode: Mode,
    ) -> Result<Planned, Error> {
        let (mirror, url, base) = self.origin_of(&placed.found, mirrors)?;
        let (base, branch, done) = match (&placed.start, base) {
            (Some(start), base) => match self.existing(&mirror, &url, base, start, mode)? {
                Ok(existing) => (
                    existing.base,
                    existing.branch.to_string(),
                    mode == Mode::Change,
                ),
                Err(reason) => return Ok(Err(StartRefusal::of(index, &url, reason))),
            },
            (None, Some(base)) => (base, name.to_string(), false),
            (None, None) if placed.listed && mode == Mode::DryRun => {
                (String::new(), name.to_string(), false)
            }
            (None, None) => (
                self.origin_base(&mirror, &url, mode)?,
                name.to_string(),
                mode == Mode::Change,
            ),
        };
        let checkout = Checkout::new(
            placed.folder.clone(),
            placed.found.source(),
            path.join(&placed.folder),
            branch,
            base,
            record::Made::clone_of(mirror),
        );
        let fetch = Fetch {
            url,
            done,
            tracks: placed.start.is_some(),
        };
        Ok(Ok((checkout, fetch)))
    }

    /// Returns the mirror below `mirrors` that a clone of `found` is made
    /// from, the URL that the mirror is fetched from, and the base that the
    /// person's repository names, or `None` for an origin.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoOrigin`] for a repository whose origin names no
    /// repository, and the failures of reading its origin and its base.
    pub(super) fn origin_of(
        &self,
        found: &Found,
        mirrors: &Path,
    ) -> Result<(PathBuf, GitRemote, Option<String>), Error> {
        Ok(match found {
            Found::Repository(repository) => {
                let url = self.backend.origin_url(&repository.root)?;
                let origin = Origin::of(url, &repository.root).ok_or_else(|| Error::NoOrigin {
                    repository: repository.root.clone(),
                })?;
                let base = self.backend.base(&repository.root)?;
                (mirrors.join(&origin.key), origin.url, Some(base))
            }
            Found::Origin { url, mirror, .. } => (mirror.clone(), (**url).clone(), None),
        })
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
        let no_branch = || no_branch(mirror, url);
        let default = if mode == Mode::DryRun {
            match self.backend.mirror_default(mirror)? {
                Some(default) => default,
                None => self
                    .backend
                    .origin_heads(mirror, url, None)?
                    .default
                    .ok_or_else(no_branch)?,
            }
        } else {
            let _lock = self.lock_mirror(mirror)?;
            self.backend.prepare_mirror(mirror)?;
            let named = self
                .backend
                .origin_heads(mirror, url, None)?
                .default
                .ok_or_else(no_branch)?;
            self.backend.fetch_mirror(mirror, url, &named)?;
            self.backend.mirror_default(mirror)?.ok_or_else(no_branch)?
        };
        Ok(format!("refs/remotes/origin/{default}"))
    }
}
