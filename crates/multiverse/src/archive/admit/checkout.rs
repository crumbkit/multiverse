//! Reading the git state of one checkout that an archive must keep.

use std::path::Path;

use crate::archive::{ArchiveId, ArchivedCheckout, ArchivedOrigin, Kept, KeptStash, pin_ref};
use crate::backend::{Backend, Head, RefHolder};
use crate::error::Error;
use crate::printable::{each_in_quotes, in_quotes};
use crate::record::WorkspaceKind;
use crate::workspaces::{CheckoutRemoval, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Returns what the archive keeps of the checkout that `planned`
    /// retires besides `HEAD`, whose branch is `current`, without its
    /// uncommitted work, which the archive commits later. A worktree's
    /// stashes, branches and tags stay in its repository, so only its
    /// per-worktree references and the commits that only the reflog of its
    /// detached `HEAD` holds are kept.
    pub(super) fn kept(
        &self,
        kind: WorkspaceKind,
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
            ..Kept::default()
        };
        if kind == WorkspaceKind::Clone {
            kept.stashes = self
                .backend
                .stash_entries(path)?
                .into_iter()
                .rev()
                .map(|entry| KeptStash {
                    commit: entry.commit,
                    message: entry.message,
                })
                .collect();
            // A branch that names what origin's branch of the same name
            // names, such as the default branch that the clone started
            // with, comes back with a rebuilt clone, so only the others are
            // kept.
            let mut held_heads = self.backend.refs_under(own, "refs/remotes/origin/")?;
            let mut held: Vec<(String, String)> = self
                .backend
                .refs_under(own, &format!("{}tags/", self.host.origin_namespace()))?;
            if let Some(mirror) = planned.checkout.mirror().filter(|dir| dir.is_dir()) {
                let mirror = RefHolder::Mirror(mirror);
                held_heads.extend(self.backend.refs_under(mirror, "refs/heads/")?);
                held.extend(self.backend.refs_under(mirror, "refs/tags/")?);
            }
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
        }
        kept.orphans = self.backend.orphans(
            path,
            &kept.references(),
            kind == WorkspaceKind::Worktree,
            &self.host,
        )?;
        Ok(kept)
    }

    /// Returns a warning for each kind of thing in the clone that `planned`
    /// retires which neither the archive keeps nor a rebuilt clone has.
    pub(super) fn unkept_names(&self, planned: &CheckoutRemoval) -> Result<Vec<String>, Error> {
        let checkout = &planned.checkout;
        if checkout.made.is_worktree() {
            return Ok(Vec::new());
        }
        let names = self
            .backend
            .local_names(&checkout.path, checkout.working_source())?;
        let mut warnings: Vec<String> = [
            ("remotes", names.remotes),
            ("hooks", names.hooks),
            ("configuration keys", names.config),
            ("exclude rules", names.excludes),
        ]
        .into_iter()
        .filter(|(_, listed)| !listed.is_empty())
        .map(|(what, listed)| {
            format!(
                "the restored clone {} will not have the {what} {}, which exist only in this clone",
                in_quotes(&checkout.name),
                each_in_quotes(&listed, ", ")
            )
        })
        .collect();
        warnings.extend(names.worktrees.iter().map(|worktree| {
            format!(
                "the worktree {worktree} was made from the clone {}, and it stops working when mxv deletes the clone", in_quotes(&checkout.name), worktree = in_quotes(&worktree)
            )
        }));
        Ok(warnings)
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
        let upstream_remote = if detached {
            None
        } else {
            self.backend.upstream_remote(&checkout.path, &branch)?
        };
        Ok(ArchivedCheckout {
            folder: checkout.name.clone(),
            path: checkout.path.clone(),
            source: checkout.source.clone(),
            origin,
            upstream: if detached {
                None
            } else {
                self.backend.upstream(&checkout.path, &branch)?
            },
            upstream_remote,
            branch,
            detached,
            base: checkout.base.clone(),
            commit,
            mirror: checkout.mirror().map(Path::to_path_buf),
            pin: pin_ref(&self.host, id.as_str(), &checkout.name),
            local_only,
            kept,
        })
    }
}
