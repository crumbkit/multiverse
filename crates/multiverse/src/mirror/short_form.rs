//! The short form of an origin, such as `github.com/acme/app`, which names
//! the host and the path and leaves the scheme and the SSH user to the
//! address that the mirror records.

use std::path::{Path, PathBuf};

use super::{LOCAL, RepoOrigin, encoded, fetched_at};
use crate::git::chosen_address;
use crate::repo_url::decoded;

/// The most directories that [`RepoOrigin::fetched_named`] lists.
const MOST_DIRECTORIES: usize = 1_000;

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

    /// Returns the short form of each origin whose path ends in exactly
    /// `name`, such as `github.com/acme/app` for `app`, in name order. It
    /// counts only an origin whose mirror below `mirrors` finished a fetch and
    /// records an address that a person chose for it. It takes no lock,
    /// contacts no origin, and runs one `git config` for each mirror of the
    /// name.
    ///
    /// It returns `None` when it cannot tell: a directory or an address cannot
    /// be read, the mirrors lie in more than 1,000 directories, or one of
    /// the origins has no short form, as one with a port or a path on this
    /// machine, so the others are not all of them.
    #[must_use]
    pub fn fetched_named(name: &str, mirrors: &Path) -> Option<Vec<String>> {
        let mut named = Vec::new();
        for mirror in mirrors_named(name, mirrors)? {
            if fetched_at(&mirror).is_none() {
                continue;
            }
            let Some(address) = chosen_address(&mirror).ok()? else {
                continue;
            };
            let short = Self::short_form_of_mirror(&mirror, mirrors)?;
            if Self::parse(&address).is_ok_and(|origin| mirrors.join(origin.key()) == mirror) {
                named.push(short);
            }
        }
        named.sort();
        Some(named)
    }
}

/// Returns the mirrors below `mirrors` whose origin's path ends in `name`, or
/// `None` when a directory cannot be read or there are more than [`MOST_DIRECTORIES`]. It
/// follows no symbolic link, because mxv makes none there.
fn mirrors_named(name: &str, mirrors: &Path) -> Option<Vec<PathBuf>> {
    // Only a mirror's directory ends in `.git`, as `directory` ensures.
    let wanted = format!("{}.git", encoded(name));
    // The key of a path keeps the path's own `.git`.
    let wanted_local = format!("{wanted}.git");
    let local = mirrors.join(LOCAL);
    let mut found = Vec::new();
    if !mirrors.try_exists().ok()? {
        return Some(found);
    }
    let mut left = vec![mirrors.to_path_buf()];
    let mut listed = 0;
    while let Some(dir) = left.pop() {
        listed += 1;
        if listed > MOST_DIRECTORIES {
            return None;
        }
        for entry in crate::store::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_dir() {
                continue;
            }
            let (path, name) = (entry.path(), entry.file_name());
            if name == wanted.as_str() || name == wanted_local.as_str() && path.starts_with(&local)
            {
                found.push(path);
            } else if !name.to_string_lossy().ends_with(".git") {
                left.push(path);
            }
        }
    }
    Some(found)
}

/// Returns the short form of the origin whose mirror has the path `key` below
/// the mirror directory.
fn of_key(key: &Path) -> Option<String> {
    let text = decoded(key.to_str()?);
    let text = text.strip_suffix(".git")?;
    let origin = RepoOrigin::parse(text).ok()?;
    (origin.short.is_some() && origin.key == key).then(|| text.to_owned())
}
