//! Brings the mirror of an origin up to date for a new clone, with as few
//! contacts one after another as the result allows.

use std::path::Path;
use std::{panic, thread};

use super::Workspaces;
use super::start::no_branch;
use crate::address::Address;
use crate::backend::Backend;
use crate::error::Error;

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
    pub(super) fn ask_and_fetch(&self, mirror: &Path, address: &Address) -> Result<(), Error> {
        let ask = || self.backend.origin_heads(mirror, &address.url, None);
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
