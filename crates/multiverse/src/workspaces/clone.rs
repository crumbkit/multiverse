//! Makes one clone from the mirror of its origin.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use super::Workspaces;
use super::start::{Fetch, default_branch};
use crate::address::Address;
use crate::backend::Backend;
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::Checkout;
use crate::store;

/// Where [`Workspaces::make_clone_at`] puts a new clone.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CloneStart<'a> {
    /// On the checkout's branch, created at this revision.
    Branch(&'a str),
    /// On the checkout's branch, which the origin has too, created at the
    /// clone's copy of the origin's branch and tracking it.
    Tracking,
    /// On a detached `HEAD` at this commit.
    Detached(&'a str),
    /// On the checkout's branch at this commit. The branch may be the one
    /// that the new clone made from its mirror's `HEAD`, which holds nothing
    /// yet, and it moves to the commit.
    Pinned(&'a str),
}

impl<B: Backend> Workspaces<B> {
    /// Makes the clone of `checkout` from its mirror, fetched from the
    /// address of `fetch` unless the plan already fetched it, on its branch, and
    /// sets its commit. It adds one to `clones` once it starts the clone,
    /// which may leave a directory behind.
    pub(super) fn make_clone(
        &self,
        checkout: &mut Checkout,
        fetch: &Fetch,
        clones: &mut usize,
    ) -> Result<(), Error> {
        let base = checkout.base.clone();
        self.make_clone_at(
            checkout,
            &fetch.address,
            if fetch.tracks {
                CloneStart::Tracking
            } else {
                CloneStart::Branch(&base)
            },
            !fetch.done,
            clones,
        )
    }

    /// Makes the clone of `checkout` from its mirror, as `start` says, and
    /// sets its commit. It brings the mirror up to date with `address` first
    /// when `fetch` is set. It adds one to `clones` once it starts the clone, which may
    /// leave a directory behind. Its callers pass only the checkouts of a
    /// workspace of clones, which the record makes [`record::Made::Clone`],
    /// so it leaves a worktree as it is.
    ///
    /// [`record::Made::Clone`]: crate::Made::Clone
    pub(crate) fn make_clone_at(
        &self,
        checkout: &mut Checkout,
        address: &Address,
        start: CloneStart<'_>,
        fetch: bool,
        clones: &mut usize,
    ) -> Result<(), Error> {
        let Some(mirror) = checkout.mirror().map(Path::to_path_buf) else {
            return Ok(());
        };
        let default = default_branch(&checkout.base);
        {
            let _lock = if fetch {
                self.lock_fetched(&mirror, address, &default)?
            } else {
                let lock = self.lock_mirror(&mirror)?;
                self.backend.prepare_mirror(&mirror)?;
                lock
            };
            *clones += 1;
            self.backend
                .clone_mirror(&mirror, &checkout.path, &address.url)?;
        }
        self.copy_excludes(checkout)?;
        let tracked = format!("refs/remotes/origin/{}", checkout.branch);
        let revision = match start {
            CloneStart::Branch(revision) => revision,
            CloneStart::Tracking => tracked.as_str(),
            CloneStart::Detached(commit) => {
                checkout.commit = Some(self.backend.detach_head(&checkout.path, commit)?);
                return Ok(());
            }
            CloneStart::Pinned(commit) => {
                if self
                    .backend
                    .branch_tip(&checkout.path, &checkout.branch)?
                    .is_some()
                {
                    // `HEAD` leaves the branch first, so moving the
                    // reference moves no files under a checked-out branch.
                    self.backend.detach_head(&checkout.path, commit)?;
                    let reference = format!("refs/heads/{}", checkout.branch);
                    self.backend.write_ref(&checkout.path, &reference, commit)?;
                    let tip = self
                        .backend
                        .switch_branch(&checkout.path, &checkout.branch)?;
                    checkout.commit = Some(tip);
                    return Ok(());
                }
                commit
            }
        };
        if self
            .backend
            .create_branch(&checkout.path, &checkout.branch, revision)?
            .is_none()
        {
            return Err(Error::CommandFailed {
                operation: "update-ref",
                dir: checkout.path.clone(),
                code: None,
                message: format!(
                    "the new clone already holds a branch named {}",
                    in_quotes(&checkout.branch)
                ),
            });
        }
        // The upstream is set before the switch, so a clone that a stopped
        // run left on the branch tracks it.
        if matches!(start, CloneStart::Tracking) {
            let merge = format!("refs/heads/{}", checkout.branch);
            self.backend
                .set_upstream(&checkout.path, &checkout.branch, "origin", &merge)?;
        }
        let commit = self
            .backend
            .switch_branch(&checkout.path, &checkout.branch)?;
        checkout.commit = Some(commit);
        Ok(())
    }

    /// Copies the `info/exclude` file of the person's repository into the
    /// clone of `checkout`, so a path that the person ignores there, such as
    /// `.env`, stays ignored in the clone, as it was in a worktree, which
    /// shared the file. A repository without the file copies nothing, and
    /// neither does a clone made from an origin, which has no repository of
    /// the person's.
    fn copy_excludes(&self, checkout: &Checkout) -> Result<(), Error> {
        // A restore can outlive the person's repository, whose exclude
        // rules are then gone with it.
        let Some(source) = checkout.working_source().filter(|source| source.is_dir()) else {
            return Ok(());
        };
        let from = self.backend.exclude_file(source)?;
        let rules = match store::read(&from) {
            Ok(rules) => rules,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => return Err(Error::StateUnreadable { path: from, source }),
        };
        let to = self.backend.exclude_file(&checkout.path)?;
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|source| Error::Unwritable {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        store::replace_file(&to, &rules)
    }

    /// Takes the lock of the mirror at `mirror`, which sits beside it as
    /// `<mirror>.lock`, waiting up to `mirror_wait` for another command to
    /// release it.
    pub(crate) fn lock_mirror(&self, mirror: &Path) -> Result<store::Lock, Error> {
        self.lock_mirror_with(mirror, |wait| wait())
    }

    /// Takes the lock of the mirror at `mirror` as
    /// [`Workspaces::lock_mirror`] does. When another command holds it, this
    /// calls `waiting` with the function that waits for the lock, so the
    /// caller can work during the wait.
    pub(super) fn lock_mirror_with(
        &self,
        mirror: &Path,
        waiting: impl FnOnce(&dyn Fn() -> Result<store::Lock, Error>) -> Result<store::Lock, Error>,
    ) -> Result<store::Lock, Error> {
        let mut lock = mirror.as_os_str().to_owned();
        lock.push(".lock");
        let busy = |error| match error {
            Error::Busy { .. } => Error::MirrorBusy {
                mirror: mirror.to_path_buf(),
            },
            other @ (Error::RepositoryNotFound { .. }
            | Error::NoOrigin { .. }
            | Error::OriginRefused { .. }
            | Error::EmptyOrigin { .. }
            | Error::NoDefaultBranch { .. }
            | Error::OriginNoBranch { .. }
            | Error::AddressUnknown { .. }
            | Error::ProgramMissing { .. }
            | Error::CommandFailed { .. }
            | Error::TimedOut { .. }
            | Error::StateUnreadable { .. }
            | Error::Unwritable { .. }
            | Error::CorruptRecord { .. }
            | Error::Inaccessible { .. }
            | Error::MismatchedRecord { .. }
            | Error::RecordMissing { .. }
            | Error::StateChanged { .. }
            | Error::TransitionRefused { .. }
            | Error::MismatchedCheckout { .. }
            | Error::WrongLock { .. }
            | Error::HostMismatch { .. }
            | Error::OtherHost { .. }
            | Error::HostDataTooLarge { .. }
            | Error::HostHookFailed { .. }
            | Error::HostFileUnkeepable { .. }
            | Error::HostFilesTooMany { .. }
            | Error::HostFileTooLarge { .. }
            | Error::HostFilesTooLarge { .. }
            | Error::ArchiveUnfinished { .. }
            | Error::NewerRecord { .. }
            | Error::ProcessUnstartable { .. }
            | Error::ProcessTable { .. }
            | Error::UnsupportedOs { .. }
            | Error::GrantsBusy { .. }
            | Error::KeychainRefused { .. }
            | Error::DatedNamesTaken { .. }
            | Error::StoppedRestoreHoldsOtherFiles { .. }
            | Error::MirrorBusy { .. }
            | Error::MirrorFetchFailed { .. }
            | Error::SshRefused { .. }
            | Error::TemplateInvalid { .. }
            | Error::TemplateAmbiguous { .. }
            | Error::ManifestUntrusted { .. }
            | Error::NoFreePort { .. }
            | Error::DockerMissing { .. }
            | Error::DockerComposeMissing { .. }
            | Error::DockerNoAddressPool { .. }
            | Error::DockerUnavailable { .. }
            | Error::DockerFailed { .. }
            | Error::DockerForeign { .. }
            | Error::Phase { .. }) => other,
        };
        match store::lock(Path::new(&lock), Duration::ZERO) {
            Err(Error::Busy { .. }) => {
                if let Some(notice) = self.mirror_notice {
                    notice(mirror, self.mirror_wait);
                }
                waiting(&|| store::lock(Path::new(&lock), self.mirror_wait).map_err(busy))
            }
            other => other.map_err(busy),
        }
    }
}
