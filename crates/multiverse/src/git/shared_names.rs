//! References whose names differ only in letter case or in their Unicode form,
//! such as the branches `Fix` and `fix`, on a file system that ignores both.
//!
//! git gives each reference that it changes a lock file named after it, and
//! often a file of its own. Two such names then need one file, so git cannot
//! delete both in one transaction, as a fetch that prunes does. The names tell
//! it on every file system and with every git, which a message of git would
//! not.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{LOCAL_DEADLINE, MOST_LISTING_BYTES, RAW_NAMES, lines, run_in_mirror, run_keeping};
use crate::error::Error;
use crate::folded::folded;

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
    Ok(parsed(&printed))
}

/// Returns the references that `printed` holds, one on each line with its object
/// before its name.
pub(super) fn parsed(printed: &str) -> Vec<Held> {
    let held = |line: &String| {
        let (object, name) = line.split_once(' ')?;
        Some(Held {
            object: object.to_owned(),
            name: name.to_owned(),
        })
    };
    lines(printed).iter().filter_map(held).collect()
}

/// Returns `name` up to each `/` and to its end.
fn parts(name: &str) -> impl Iterator<Item = &str> {
    let ends = name.match_indices('/').map(|(at, _)| at);
    ends.chain([name.len()]).filter_map(|end| name.get(..end))
}

/// Returns the [`folded`] form of each part of `names` that has two spellings.
fn respelled<'a>(names: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut found = HashSet::new();
    for part in names.into_iter().flat_map(parts) {
        let form = folded(part);
        if *seen.entry(form.clone()).or_insert(part) != part {
            found.insert(form);
        }
    }
    found
}

/// Reports whether two of `names`, up to a `/` or to their ends, have one
/// [`folded`] form, as `Fix` and `fix`, `Fix` and `fix/a`, or `Feat/a` and
/// `feat/b` do, so that a file system that ignores case could need one file or
/// directory for both. The names tell it on every file system and with every
/// git, which a message of git would not.
pub(super) fn share_a_file<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    !respelled(names).is_empty()
}

/// Returns `held` without each reference whose name shares a file with the name
/// of another one, as [`share_a_file`] says.
pub(super) fn without_shared(mut held: Vec<Held>) -> Vec<Held> {
    let respelled = respelled(held.iter().map(|held| held.name.as_str()));
    held.retain(|held| !parts(&held.name).any(|part| respelled.contains(&folded(part))));
    held
}

/// Returns the name of each reference of `held` that is not in `kept` and that
/// differs only in letter case or in its Unicode form from another one of
/// `held`. It returns none when `kept` is empty, because a source without any
/// reference is more likely a source that did not answer as it should.
pub(super) fn gone_beside_another(held: &[Held], kept: &HashSet<String>) -> Vec<String> {
    if kept.is_empty() {
        return Vec::new();
    }
    let mut spellings: HashMap<String, usize> = HashMap::new();
    for held in held {
        *spellings.entry(folded(&held.name)).or_default() += 1;
    }
    held.iter()
        .map(|held| &held.name)
        .filter(|name| !kept.contains(*name))
        .filter(|name| spellings.get(&folded(name)).is_some_and(|count| *count > 1))
        .cloned()
        .collect()
}

/// Deletes each of `names` from `mirror`, each in a transaction of its own, and
/// stops at the first that fails. The objects stay.
pub(super) fn delete_each(mirror: &Path, names: &[String]) -> Result<(), Error> {
    names.iter().try_for_each(|name| {
        let args = ["update-ref", "-d", name];
        let args = RAW_NAMES.iter().chain(&args);
        run_in_mirror(mirror, args, "update-ref -d", LOCAL_DEADLINE)?
            .ok("update-ref -d", mirror)
            .map(drop)
    })
}
