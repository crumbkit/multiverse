//! Naming the directory that makes an archive's record too large.

use std::collections::BTreeMap;

use crate::archive::admit::ArchivePlan;
use crate::archive::ignored::IgnoredSource;
use crate::archive::root::Scanned;

/// Returns the directory of an ignored file that holds it: the ignored
/// directory of `directories` that git reports as a whole, or else the
/// directory that the file lies in. Both are relative to the workspace's
/// directory and end with `/`.
fn directory_of(source: &IgnoredSource, directories: &[String]) -> Option<String> {
    let path = source.archived();
    directories
        .iter()
        .find(|directory| path.starts_with(directory.as_str()))
        .cloned()
        .or_else(|| {
            path.rsplit_once('/')
                .map(|(directory, _)| format!("{directory}/"))
        })
}

/// Returns the directory that holds the most of the files that the record of
/// `plan` lists, among the ignored files that it keeps and the extra entries
/// `scanned` of the workspace's directory. A path is relative to the
/// workspace's directory and ends with `/`, such as `app/.venv/`. Of two
/// directories with as many files, the first by name counts.
pub(super) fn largest(plan: &ArchivePlan, scanned: &Scanned) -> Option<String> {
    let directories: Vec<String> = plan
        .removal
        .ignored
        .iter()
        .filter(|item| item.ends_with('/'))
        .filter_map(|item| item.split_once(": "))
        .map(|(folder, path)| format!("{folder}/{path}"))
        .collect();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let ignored = plan
        .ignored
        .iter()
        .filter_map(|source| directory_of(source, &directories));
    let root = scanned.entries.iter().filter_map(|entry| {
        entry
            .path
            .split_once('/')
            .map(|(directory, _)| format!("{directory}/"))
    });
    for directory in ignored.chain(root) {
        *counts.entry(directory).or_default() += 1;
    }
    counts
        .into_iter()
        .rev()
        .max_by_key(|(_, count)| *count)
        .map(|(directory, _)| directory)
}
