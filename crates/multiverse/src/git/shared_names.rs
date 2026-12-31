//! References whose names differ only in letter case, such as the branches
//! `Fix` and `fix`, on a file system that ignores case.
//!
//! git gives each reference that it changes a lock file named after it, and
//! often a file of its own. Two such names then need one file, so git cannot
//! delete both in one transaction, as a fetch that prunes does. The names tell
//! it on every file system and with every git, which a message of git would
//! not.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{LOCAL_DEADLINE, MOST_LISTING_BYTES, archive, lines, run_keeping};
use crate::backend::RefHolder;
use crate::error::Error;

#[cfg(test)]
mod tests;

/// A reference and the object that it names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Held {
    /// The object's id.
    pub(super) object: String,
    /// The whole name of the reference.
    pub(super) name: String,
}

/// Lists the references of `dir` below `prefixes`, with `options` before the
/// git command.
pub(super) fn listed(
    dir: &Path,
    options: &[&str],
    prefixes: &[String],
) -> Result<Vec<Held>, Error> {
    let mut args: Vec<&str> = options.to_vec();
    args.extend(["for-each-ref", "--format=%(objectname) %(refname)"]);
    args.extend(prefixes.iter().map(String::as_str));
    let printed = run_keeping(
        dir,
        args,
        "for-each-ref",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("for-each-ref", dir)?;
    Ok(lines(&printed)
        .iter()
        .filter_map(|line| {
            let (object, name) = line.split_once(' ')?;
            Some(Held {
                object: object.to_owned(),
                name: name.to_owned(),
            })
        })
        .collect())
}

/// Reports whether two of `names`, up to a `/` or to their ends, differ only in
/// letter case, as `Fix` and `fix`, `Fix` and `fix/a`, or `Feat/a` and
/// `feat/b` do, so that a file system that ignores case could need one file or
/// directory for both. The names tell it on every file system and with every
/// git, which a message of git would not.
pub(super) fn share_a_file<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen: HashMap<String, &str> = HashMap::new();
    names.into_iter().any(|name| {
        name.match_indices('/')
            .map(|(at, _)| at)
            .chain([name.len()])
            .filter_map(|end| name.get(..end))
            .any(|part| {
                seen.insert(part.to_lowercase(), part)
                    .is_some_and(|other| other != part)
            })
    })
}

/// Returns the name of each reference of `held` that is not in `kept` and that
/// differs only in letter case from another one of `held`. It returns none
/// when `kept` is empty, because a source without any reference is more
/// likely a source that did not answer as it should.
pub(super) fn gone_beside_another(held: &[Held], kept: &HashSet<String>) -> Vec<String> {
    if kept.is_empty() {
        return Vec::new();
    }
    let mut spellings: HashMap<String, usize> = HashMap::new();
    for held in held {
        *spellings.entry(held.name.to_lowercase()).or_default() += 1;
    }
    held.iter()
        .map(|held| &held.name)
        .filter(|name| !kept.contains(*name))
        .filter(|name| {
            spellings
                .get(&name.to_lowercase())
                .is_some_and(|count| *count > 1)
        })
        .cloned()
        .collect()
}

/// Deletes each of `names` from the repository that `holder` names, each in a
/// transaction of its own, and stops at the first that fails. The objects
/// stay.
pub(super) fn delete_each(holder: RefHolder<'_>, names: &[String]) -> Result<(), Error> {
    names
        .iter()
        .try_for_each(|name| archive::delete_ref(holder, name))
}
