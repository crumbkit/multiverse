//! The part of a workspace's `AGENTS.md` that mxv wrote, which `add` replaces
//! while it keeps every other byte of the file.
//!
//! No marker says which part is mxv's. `add` generates each text that this
//! release and the earlier ones write for the checkouts before the `add`, and
//! looks for them in the file.

use std::ops::Range;
use std::path::PathBuf;

use super::Workspaces;
use crate::backend::Backend;
use crate::error::Error;
use crate::record::Workspace;
use crate::repo_url::GitRemote;
use crate::store::{self, Kept};

/// The most bytes of an `AGENTS.md` that `add` reads. It leaves a larger
/// file as it is.
const MOST_AGENTS_BYTES: u64 = 4 * 1024 * 1024;

/// Whether `AGENTS.md` lists the new checkout of an `add`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Listed {
    /// The file lists it.
    Yes,
    /// mxv did not find its own text in the file, and left the file as it
    /// was.
    No,
}

/// The `AGENTS.md` of a workspace during one `add`.
pub(super) struct Listing {
    /// The file.
    path: PathBuf,
    /// This release's text for the checkouts before the `add`.
    text: String,
    /// The texts that earlier releases wrote for those checkouts.
    earlier: Vec<String>,
    /// The texts that an `add` that stopped, which this one resumes, can
    /// have written, with its unfinished checkout.
    stopped: Vec<String>,
    /// What this `add` puts back when it fails, once it wrote the file.
    was: Option<Kept>,
}

impl<B: Backend> Workspaces<B> {
    /// Returns the listing for an `add` to the workspace whose record without
    /// the new checkout is `before`. `stopped` is the record that an `add`
    /// that stopped left, when this one resumes it, and `origin` is the
    /// origin of the new checkout, for a stopped clone that is gone.
    pub(super) fn listing(
        &self,
        before: &Workspace,
        stopped: Option<&Workspace>,
        origin: &GitRemote,
    ) -> Result<Listing, Error> {
        let mut earlier = self.written_agents(before)?;
        let text = earlier.remove(0);
        let stopped = match stopped {
            Some(stopped) => self.written_agents_from(stopped, origin)?,
            None => Vec::new(),
        };
        Ok(Listing {
            path: before.agents_file(),
            text,
            earlier,
            stopped,
            was: None,
        })
    }
}

impl Listing {
    /// Takes the text of a stopped `add` out of the file when it differs from
    /// `next`, the text that this `add` is about to write, such as when the
    /// stopped one started on another branch. The caller writes the record,
    /// which forgets the stopped checkout, only afterwards, so at each moment
    /// the file holds the text of the record or of the finished checkouts,
    /// and a later run recognises it.
    pub(super) fn take_back_stopped(&self, next: &str) -> Result<(), Error> {
        if let Some((held, mode)) = self.held()
            && !held.contains(next)
            && let Some(back) = self.without_stopped(&held)
        {
            store::replace_file_as(&self.path, back.as_bytes(), mode)?;
        }
        Ok(())
    }

    /// Writes `next`, the text with the new checkout, in place of mxv's own
    /// text in the file, or as the file when there is none. It writes nothing
    /// when the file already holds `next`, or holds not exactly one text of
    /// mxv's, or is not a regular file of UTF-8 text.
    pub(super) fn list(&mut self, next: &str) -> Result<Listed, Error> {
        let (bytes, mode) = match Kept::unlinked(&self.path, MOST_AGENTS_BYTES) {
            Some(Kept::File { bytes, mode }) => (bytes, mode),
            Some(Kept::Nothing) => {
                store::replace_file(&self.path, next.as_bytes())?;
                self.was = Some(Kept::Nothing);
                return Ok(Listed::Yes);
            }
            None => return Ok(Listed::No),
        };
        let Ok(held) = String::from_utf8(bytes) else {
            return Ok(Listed::No);
        };
        if held.contains(next) {
            // The stopped `add` wrote it, so a failure of this one takes it
            // out again.
            if !self.stopped.is_empty() {
                self.stopped.push(next.to_owned());
            }
            return Ok(Listed::Yes);
        }
        let own = [&self.text]
            .into_iter()
            .chain(&self.earlier)
            .chain(&self.stopped);
        let Some(place) = only_place(&held, own) else {
            return Ok(Listed::No);
        };
        let listed = spliced(&held, place, next);
        store::replace_file_as(&self.path, listed.as_bytes(), mode)?;
        let was = self.without_stopped(&held).unwrap_or(held);
        self.was = Some(Kept::File {
            bytes: was.into_bytes(),
            mode,
        });
        Ok(Listed::Yes)
    }

    /// Puts back what was in the file before this `add` wrote it, without the
    /// text of a stopped `add` that this one resumed.
    pub(super) fn undo(&self) -> Result<(), Error> {
        if let Some(was) = &self.was {
            return was.put_back(&self.path);
        }
        match self.held() {
            Some((held, mode)) => match self.without_stopped(&held) {
                Some(back) => store::replace_file_as(&self.path, back.as_bytes(), mode),
                None => Ok(()),
            },
            None => Ok(()),
        }
    }

    /// Returns the text of the file and its permission bits, or `None` when
    /// it is not a regular file of UTF-8 text.
    fn held(&self) -> Option<(String, u32)> {
        match Kept::unlinked(&self.path, MOST_AGENTS_BYTES)? {
            Kept::File { bytes, mode } => Some((String::from_utf8(bytes).ok()?, mode)),
            Kept::Nothing => None,
        }
    }

    /// Returns `held` with this release's text for the checkouts before the
    /// `add` in place of the text of the stopped one, or `None` when it does
    /// not hold exactly one.
    fn without_stopped(&self, held: &str) -> Option<String> {
        only_place(held, &self.stopped).map(|place| spliced(held, place, &self.text))
    }
}

/// Returns where `held` holds one of `texts`, or `None` when it holds none, or
/// holds them at more than one place.
fn only_place<'a>(held: &str, texts: impl IntoIterator<Item = &'a String>) -> Option<Range<usize>> {
    let mut places = texts
        .into_iter()
        .filter(|text| !text.is_empty())
        .flat_map(|text| {
            held.match_indices(text.as_str())
                .map(|(start, found)| start..start + found.len())
        });
    let first = places.next()?;
    // Two releases can write the same text for a workspace.
    places.all(|place| place == first).then_some(first)
}

/// Returns `held` with `text` in place of what is at `place`.
fn spliced(held: &str, place: Range<usize>, text: &str) -> String {
    let mut whole = held.to_owned();
    whole.replace_range(place, text);
    whole
}
