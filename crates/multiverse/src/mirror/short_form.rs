//! The short form of an origin, such as `github.com/acme/app`, which names
//! the host and the path and leaves the scheme and the SSH user to the
//! address that the mirror records.

use std::path::Path;

use super::RepoOrigin;
use crate::repo_url::decoded;

impl RepoOrigin {
    /// Returns the short form of the origin, or `None` when it has none that
    /// [`RepoOrigin::parse`] reads as an origin with the same mirror, such as
    /// one with a port of its own, a host without a dot or a `file://` URL. A
    /// step that mxv prints names the origin of a committed file by it.
    #[must_use]
    pub fn short_form(&self) -> Option<String> {
        self.short.clone().or_else(|| of_key(&self.key))
    }

    /// Returns the short form of the origin whose mirror is at `mirror`,
    /// below the mirror directory `mirrors`, or `None` when it has none.
    #[must_use]
    pub fn short_form_of_mirror(mirror: &Path, mirrors: &Path) -> Option<String> {
        of_key(mirror.strip_prefix(mirrors).ok()?)
    }
}

/// Returns the short form of the origin whose mirror has the path `key` below
/// the mirror directory.
fn of_key(key: &Path) -> Option<String> {
    let text = decoded(key.to_str()?);
    let text = text.strip_suffix(".git")?;
    let origin = RepoOrigin::parse(text).ok()?;
    (origin.short.is_some() && origin.key == key).then(|| text.to_owned())
}
