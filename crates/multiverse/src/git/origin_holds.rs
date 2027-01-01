//! What `origin` holds, as the count of the commits that only a clone holds
//! takes it: the heads and tags of the clone's mirror, and the branches of
//! `origin` that the clone last fetched. The expiry of an archive reads a
//! mirror with [`names`] too.
//!
//! mxv gives git the mirror's objects by their ids, and writes nothing into the
//! clone.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::shared_names::{Held, parsed, without_shared};
use super::{MOST_LISTING_BYTES, RAW_NAMES, Reads};
use crate::error::Error;
use crate::host::Host;
use crate::store;

#[cfg(test)]
mod tests;

/// The kinds of names of a mirror that hold commits for the count.
const KINDS: [&str; 2] = ["refs/heads/", "refs/tags/"];

/// Why an entry that git never makes below the names of a mirror fails a read.
const STRANGE: &str = "it is neither a folder nor a regular file";

/// What `origin` holds for one repository.
pub(super) struct OriginHolds {
    /// The host's origin namespace, such as `refs/mxv/origin/`, in which an
    /// earlier mxv kept copies of what the mirror held.
    namespace: String,
    /// The id of each object that a head or tag of the mirror names, or `None`
    /// for a repository that shares no mirror.
    mirror: Option<BTreeSet<String>>,
}

impl OriginHolds {
    /// Reads what the mirror of the checkout at `checkout` holds, as of the
    /// mirror's last fetch. It contacts no remote.
    ///
    /// # Errors
    ///
    /// Returns the failure to read which mirror the checkout shares, or to read
    /// that mirror.
    pub(super) fn of(checkout: &Path, host: &Host) -> Result<Self, Error> {
        let mirror = shared_mirror(checkout)?;
        Ok(Self {
            namespace: host.origin_namespace(),
            mirror: mirror
                .map(|mirror| names(&mirror).map(ids_of))
                .transpose()?,
        })
    }

    /// Returns what `origin` holds for a repository that shares no mirror, such
    /// as a submodule.
    pub(super) fn without_mirror(host: &Host) -> Self {
        Self {
            namespace: host.origin_namespace(),
            mirror: None,
        }
    }

    /// Returns the start of the name of each reference that an earlier mxv
    /// copied from the mirror.
    pub(super) fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Returns the arguments that name the references of the repository itself
    /// which show what `origin` holds. Beside a mirror, an earlier copy counts
    /// only below `notes/`, because the mirror holds no notes.
    pub(super) fn references(&self) -> [String; 2] {
        let notes = if self.mirror.is_some() { "notes/" } else { "" };
        [
            "--remotes=origin".to_owned(),
            format!("--glob={}{notes}*", self.namespace),
        ]
    }

    /// Returns the ids of the objects that the mirror holds, one on each line
    /// after `sign`, for the standard input of a git command with `--stdin`, or
    /// `None` when there is none.
    pub(super) fn ids(&self, sign: &str) -> Option<Vec<u8>> {
        let ids = self.mirror.as_ref().filter(|ids| !ids.is_empty())?;
        Some(input_of(ids, sign))
    }
}

/// Returns the mirror that `checkout` shares objects with, read from its
/// alternates file, or `None` when it shares none.
fn shared_mirror(checkout: &Path) -> Result<Option<PathBuf>, Error> {
    let objects = checkout.join(".git").join("objects");
    let path = objects.join("info").join("alternates");
    let alternates = match store::read_to_string(&path) {
        Ok(alternates) => alternates,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(source) => return Err(Error::Inaccessible { path, source }),
    };
    Ok(alternates
        .lines()
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .and_then(|line| objects.join(line).parent().map(Path::to_path_buf)))
}

/// Returns each of `ids` on a line of its own after `sign`, for the standard
/// input of a git command with `--stdin`.
pub(super) fn input_of(ids: &BTreeSet<String>, sign: &str) -> Vec<u8> {
    let input: String = ids.iter().map(|id| format!("{sign}{id}\n")).collect();
    input.into_bytes()
}

/// Returns the id of each object that `held` names.
pub(super) fn ids_of(held: Vec<Held>) -> BTreeSet<String> {
    held.into_iter().map(|held| held.object).collect()
}

/// Returns the heads and tags of `mirror` that show what `origin` holds: each
/// one except those that share a file with another one, as [`without_shared`]
/// says.
///
/// # Errors
///
/// Returns the failure to read a name, or a place where the mirror keeps its
/// names.
pub(super) fn names(mirror: &Path) -> Result<Vec<Held>, Error> {
    const OPERATION: &str = "for-each-ref";
    let mut args = RAW_NAMES.to_vec();
    args.extend([OPERATION, "--format=%(objectname) %(refname)"]);
    args.extend(KINDS);
    let found = Reads::git_dir(mirror).run_keeping(&args, OPERATION, MOST_LISTING_BYTES)?;
    // git leaves out a name that it cannot read, with a warning alone.
    let unread = found.stderr.lines().any(|line| {
        let warns = ["warning: ", "error: "]
            .iter()
            .any(|word| line.starts_with(word));
        warns && line.contains("refs/")
    });
    if !found.status.success() || unread {
        return Err(found.failure(OPERATION, mirror));
    }
    has_readable_names(mirror)?;
    Ok(without_shared(parsed(&found.stdout)))
}

/// Checks that mxv can read each place where `mirror` keeps its names, and that
/// it holds only folders and regular files below its heads and tags.
fn has_readable_names(mirror: &Path) -> Result<(), Error> {
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        |source| Error::Inaccessible { path, source }
    };
    let tables = mirror.join("reftable");
    if tables.is_dir() {
        let list = tables.join("tables.list");
        return store::read_to_string(&list)
            .map(drop)
            .map_err(failed(&list));
    }
    let refs = mirror.join("refs");
    store::read_dir(&refs).map_err(failed(&refs))?;
    let mut folders = KINDS.map(|kind| mirror.join(kind)).to_vec();
    for folder in &folders {
        store::read_dir(folder).map_err(failed(folder))?;
    }
    // git deletes an empty folder below these two at any time.
    let gone = |error: &io::Error| {
        matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    };
    while let Some(folder) = folders.pop() {
        let entries = match store::read_dir(&folder) {
            Err(error) if gone(&error) => continue,
            entries => entries.map_err(failed(&folder))?,
        };
        for entry in entries {
            let path = entry.map_err(failed(&folder))?.path();
            match fs::symlink_metadata(&path) {
                Ok(found) if found.is_dir() => folders.push(path),
                Ok(found) if found.is_file() => {}
                Ok(_) => return Err(failed(&path)(io::Error::other(STRANGE))),
                Err(error) if gone(&error) => {}
                Err(error) => return Err(failed(&path)(error)),
            }
        }
    }
    Ok(())
}
