//! What an `add` that resumes an unfinished checkout needs, and what a `new`
//! that makes a clone's mirror again names. `new`, `add` and the
//! failure that names the next `add` read the same rules here, so a step
//! that mxv prints is one that they take.

use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::mirror::{Origin, RepoOrigin};
use crate::record::{Checkout, Workspace};
use crate::workspaces::Workspaces;

impl Workspace {
    /// Leaves the unfinished checkout in the folder `folder` out of the
    /// record, as the `add` that resumes it does before it plans the clone.
    pub(super) fn leave_out_unfinished(&mut self, folder: &str) {
        self.checkouts
            .retain(|checkout| checkout.commit.is_some() || checkout.name != folder);
    }

    /// Returns the workspace's one checkout when an `add` of a second one
    /// needs the workspace manifest of two checkouts: the workspace
    /// manifest that is there has paths relative to that checkout.
    pub(super) fn checkout_that_needs_manifest(&self) -> Option<&Checkout> {
        self.checkouts
            .first()
            .filter(|_| !self.has_several_checkouts() && self.manifest_inputs().workspace.is_some())
    }

    /// Returns the checkout whose workspace manifest the `add` that resumes
    /// [`Workspace::unfinished_checkout`] needs replaced, or `None` when
    /// that `add` runs without a manifest.
    #[must_use]
    pub fn resume_needs_manifest(&self) -> Option<Checkout> {
        let folder = &self.unfinished_checkout()?.name;
        let mut others = self.clone();
        others.leave_out_unfinished(folder);
        others.checkout_that_needs_manifest().cloned()
    }
}

impl RepoOrigin {
    /// Returns the path of the origin's mirror below `mirrors`, the mirror
    /// directory. Two origins have one mirror only when they name one
    /// repository.
    #[must_use]
    pub fn mirror_in(&self, mirrors: &Path) -> PathBuf {
        mirrors.join(self.key())
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the path of the repository whose `new` makes the mirror of
    /// `checkout` again, because its origin has that mirror: the repository
    /// that the clone was made from, or else the clone itself. A `new` of the
    /// clone fetches from the clone's own origin and records no address. It
    /// returns `None` for a worktree, and when neither has an origin with that
    /// mirror, as after the person gave the clone another origin too.
    #[must_use]
    pub fn repo_of_mirror(&self, checkout: &Checkout) -> Option<PathBuf> {
        let mirror = checkout.mirror();
        let mirrors = self.mirrors.as_path();
        let has_mirror = |repository: &Path| {
            self.backend
                .origin_url(repository)
                .ok()
                .and_then(|remote| Origin::of(remote, repository))
                .is_some_and(|origin| mirrors.join(&origin.key) == mirror)
        };
        if let Some(source) = checkout.working_source()
            && let Ok(repository) = self.backend.repository(source)
            && has_mirror(&repository.root)
        {
            return Some(source.to_path_buf());
        }
        has_mirror(&checkout.path).then(|| checkout.path.clone())
    }
}
