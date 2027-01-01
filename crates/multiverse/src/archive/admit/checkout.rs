//! Reading the git state of one checkout that an archive must keep.

use crate::address::holds_sign_in;
use crate::archive::{ArchiveId, ArchivedCheckout, ArchivedOrigin, Kept, KeptStash, pin_ref};
use crate::backend::{Backend, Head, RefHolder};
use crate::error::Error;
use crate::workspaces::{CheckoutRemoval, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Returns what the archive keeps of the checkout that `planned`
    /// retires besides `HEAD`, whose branch is `current`, without its
    /// uncommitted work, which the archive commits later.
    pub(super) fn kept(
        &self,
        planned: &CheckoutRemoval,
        current: Option<&str>,
    ) -> Result<Kept, Error> {
        let path = &planned.checkout.path;
        let own = RefHolder::Repository(path);
        let mut kept = Kept {
            worktree: self
                .backend
                .refs_under(own, "refs/worktree/")?
                .into_iter()
                .collect(),
            stashes: self
                .backend
                .stash_entries(path)?
                .into_iter()
                .rev()
                .map(|entry| KeptStash {
                    commit: entry.commit,
                    message: entry.message,
                })
                .collect(),
            ..Kept::default()
        };
        // A branch that names what origin's branch of the same name
        // names, such as the default branch that the clone started
        // with, comes back with a rebuilt clone, so only the others are
        // kept.
        let mut held_heads = self.backend.refs_under(own, "refs/remotes/origin/")?;
        // Only without a mirror does a copy that an earlier mxv made of a tag
        // of origin show what origin holds.
        let mirror = planned.checkout.mirror();
        let held = if mirror.is_dir() {
            let mirror = RefHolder::Mirror(mirror);
            held_heads.extend(self.backend.refs_under(mirror, "refs/heads/")?);
            self.backend.refs_under(mirror, "refs/tags/")?
        } else {
            self.backend.refs_under(own, "refs/mxv/origin/tags/")?
        };
        kept.branches = self
            .backend
            .refs_under(own, "refs/heads/")?
            .into_iter()
            .filter(|branch| Some(branch.0.as_str()) != current && !held_heads.contains(branch))
            .collect();
        kept.tags = self
            .backend
            .refs_under(own, "refs/tags/")?
            .into_iter()
            .filter(|tag| !held.contains(tag))
            .collect();
        kept.orphans = self.backend.orphans(path, &kept.references())?;
        Ok(kept)
    }

    /// Returns the record of the checkout that `planned` retires, at
    /// `commit`, the commit of its `head`, with the pin of the archive `id`
    /// and what the archive `kept` besides.
    pub(super) fn archived(
        &self,
        planned: &CheckoutRemoval,
        head: Head,
        commit: String,
        local_only: Vec<String>,
        kept: Kept,
        id: &ArchiveId,
    ) -> Result<ArchivedCheckout, Error> {
        let checkout = &planned.checkout;
        let detached = head.branch.is_none();
        let branch = head.branch.unwrap_or_else(|| checkout.branch.clone());
        let origin = match self.backend.origin_url(&checkout.path) {
            Ok(url) => Some(ArchivedOrigin::from(url.url().clone())),
            Err(Error::NoOrigin { .. }) => None,
            Err(error) => return Err(error),
        };
        let (mut upstream, mut upstream_remote) = (None, None);
        if !detached {
            upstream = self.backend.upstream(&checkout.path, &branch)?;
            upstream_remote = self.backend.upstream_remote(&checkout.path, &branch)?;
        }
        // The record holds no credential, so such an upstream stays out of it.
        if upstream_remote.as_deref().is_some_and(holds_sign_in) {
            (upstream, upstream_remote) = (None, None);
        }
        Ok(ArchivedCheckout {
            folder: checkout.name.clone(),
            path: checkout.path.clone(),
            source: checkout.source.clone(),
            origin,
            upstream,
            upstream_remote,
            branch,
            detached,
            base: checkout.base.clone(),
            commit,
            mirror: checkout.mirror.clone(),
            pin: pin_ref(id.as_str(), &checkout.name),
            local_only,
            kept,
        })
    }
}
