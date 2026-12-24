//! What an `add` that resumes an unfinished checkout needs. `add` and the
//! failure that names the next `add` read the same rules here, so a step
//! that mxv prints is one that `add` takes.

use std::path::{Path, PathBuf};

use crate::mirror::RepoOrigin;
use crate::record::{Checkout, Workspace};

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
