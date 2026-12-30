//! Brings the mirror of an origin up to date for a new clone, with as few
//! contacts one after another as the result allows.
//!
//! Commands that use one origin at the same time take turns with its mirror's
//! lock. A command that has to wait lists the origin's references meanwhile,
//! from its own address and with its own sign-in. With the lock, it compares
//! the listing with the mirror, and fetches only when they differ. The
//! listing began after the command did, so a mirror that equals it is as
//! fresh as a fetch at that moment would have made it. The comparison needs no
//! record of who fetched what and when: it holds after a fetch that stopped
//! halfway, after a change of the clock and beside any other version of mxv,
//! and a command that the origin refuses never passes it.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;
use std::{panic, thread};

use super::Workspaces;
use super::start::no_branch;
use crate::address::{Address, ChosenBy};
use crate::backend::{Backend, OriginHeads, RefHolder};
use crate::error::Error;
use crate::git::FETCH_DEADLINE;
use crate::mirror::fetched_at;
use crate::store::Lock;

/// The deadline of the listing that a command makes while it waits for the
/// lock of a mirror. The command can hold the lock before the listing ends, and
/// other commands wait for it then, so the listing and a whole fetch after it
/// stay within [`MIRROR_WAIT`](super::MIRROR_WAIT). A slower listing counts as
/// failed.
pub(super) const LISTING_DEADLINE: Duration = Duration::from_secs(10);

/// Runs `beside` in a thread of its own while this thread runs `here`, and
/// returns both results. When the machine starts no thread, `beside` does not
/// run and its result is `None`.
fn beside<R: Send, H>(
    beside: impl FnOnce() -> R + Send,
    here: impl FnOnce() -> H,
) -> (Option<R>, H) {
    thread::scope(|scope| {
        let helper = thread::Builder::new().spawn_scoped(scope, beside);
        let here = here();
        let beside = helper.ok().map(|helper| match helper.join() {
            Ok(result) => result,
            Err(panicked) => panic::resume_unwind(panicked),
        });
        (beside, here)
    })
}

impl<B: Backend> Workspaces<B> {
    /// Takes the lock of the mirror at `mirror`, makes the mirror when it does
    /// not exist, and brings it up to date with the origin at `address`, with
    /// `default` as the branch that the mirror's `HEAD` names. It returns the
    /// lock, so the caller can read or clone the mirror as it is now.
    ///
    /// # Errors
    ///
    /// Returns the failures of the lock and of the fetch.
    pub(super) fn lock_fetched(
        &self,
        mirror: &Path,
        address: &Address,
        default: &str,
    ) -> Result<Lock, Error> {
        let (lock, listed) = self.lock_and_list(mirror, address)?;
        self.backend.prepare_mirror(mirror)?;
        if !listed.is_some_and(|listed| self.is_current(mirror, address, &listed, default)) {
            self.backend.fetch_mirror(mirror, address, default)?;
        }
        Ok(lock)
    }

    /// Does what [`Workspaces::lock_fetched`] does, with the default branch
    /// that the origin names.
    ///
    /// # Errors
    ///
    /// Returns the failure of the lock, and those of
    /// [`Workspaces::ask_and_fetch`].
    pub(super) fn lock_asked_and_fetched(
        &self,
        mirror: &Path,
        address: &Address,
    ) -> Result<Lock, Error> {
        let (lock, listed) = self.lock_and_list(mirror, address)?;
        self.backend.prepare_mirror(mirror)?;
        // The origin can name another default branch by now, so a listing that
        // differs from the mirror does not decide which one to fetch.
        let current = listed.is_some_and(|listed| {
            let default = listed.default.as_deref();
            default.is_some_and(|default| self.is_current(mirror, address, &listed, default))
        });
        if !current {
            self.ask_and_fetch(mirror, address)?;
        }
        Ok(lock)
    }

    /// Takes the lock of the mirror at `mirror`. When another command holds
    /// it, this lists the references of the origin at `address` during the
    /// wait and returns the listing with the lock. The listing is `None` when
    /// the lock was free, and when the listing failed or missed
    /// [`LISTING_DEADLINE`]: the caller then contacts
    /// the origin itself, and reports that failure.
    fn lock_and_list(
        &self,
        mirror: &Path,
        address: &Address,
    ) -> Result<(Lock, Option<OriginHeads>), Error> {
        let mut listed = None;
        let lock = self.lock_mirror_with(mirror, |wait| {
            let list = || {
                self.backend
                    .origin_heads(mirror, &address.url, None, LISTING_DEADLINE)
            };
            let (listing, lock) = beside(list, wait);
            listed = listing.and_then(Result::ok);
            lock
        })?;
        Ok((lock, listed))
    }

    /// Reports whether a fetch of the mirror at `mirror` from `address`, with
    /// `default` as the default branch, would change nothing, where `listed`
    /// is what the origin holds: the mirror holds exactly its branches and
    /// tags, its `HEAD` names `default`, and it records `address` when the
    /// person chose that. A check that fails counts as a difference. The
    /// caller holds the mirror's lock.
    fn is_current(
        &self,
        mirror: &Path,
        address: &Address,
        listed: &OriginHeads,
        default: &str,
    ) -> bool {
        let holds = |prefix: &str, listed: &[(String, String)]| {
            self.backend
                .refs_under(RefHolder::Mirror(mirror), prefix)
                .is_ok_and(|held| {
                    held.iter().collect::<BTreeSet<_>>() == listed.iter().collect::<BTreeSet<_>>()
                })
        };
        let recorded = || match address.chosen_by {
            ChosenBy::Person => self
                .backend
                .mirror_origin(mirror)
                .is_ok_and(|origin| origin == Some(address.url.url().to_string())),
            ChosenBy::Committed => true,
        };
        fetched_at(mirror).is_some()
            && self
                .backend
                .mirror_default(mirror)
                .is_ok_and(|head| head.as_deref() == Some(default))
            && recorded()
            && holds("refs/heads/", &listed.branches)
            && holds("refs/tags/", &listed.tags)
    }

    /// Asks the origin at `address` for its default branch, and fetches its
    /// prepared mirror at `mirror` with that branch as the mirror's `HEAD`.
    /// The caller holds the mirror's lock.
    ///
    /// Both contacts run at the same time when the mirror already names a
    /// default branch, because the origin rarely names another one. When it
    /// does, the mirror is fetched once more for the branch that the origin
    /// names. A mirror without a default branch, such as a new one, is
    /// fetched after the origin has answered.
    ///
    /// # Errors
    ///
    /// Returns the failure of the question first, then
    /// [`Error::OriginNoBranch`] when the origin's `HEAD` names no branch,
    /// and then the failure of the fetch.
    fn ask_and_fetch(&self, mirror: &Path, address: &Address) -> Result<(), Error> {
        let ask = || {
            self.backend
                .origin_heads(mirror, &address.url, None, FETCH_DEADLINE)
        };
        let (asked, fetched) = match self.backend.mirror_default(mirror)? {
            Some(last) => {
                let fetch = || self.backend.fetch_mirror(mirror, address, &last);
                let (asked, fetched) = beside(ask, fetch);
                (asked, Some((last, fetched)))
            }
            None => (None, None),
        };
        let named = asked
            .unwrap_or_else(ask)?
            .default
            .ok_or_else(|| no_branch(mirror, &address.url))?;
        match fetched {
            Some((last, fetched)) if last == named => fetched,
            _ => self.backend.fetch_mirror(mirror, address, &named),
        }
    }
}
