//! The last line of the question of `mxv clean`, which says what a yes does.

use super::archiving::Why;
use super::candidate::Candidate;
use super::repair::Repairs;
use super::row::{from_manifest, workspaces_text};
use crate::question::ending::{a_yes, declared_paths};

/// Returns the last line of the question of a run that makes `repairs`,
/// deletes the disposable directories of `picked` and archives `archived`.
///
/// `picked` holds no workspace that the archive pass archives, so the line
/// counts each workspace once. An archive drops ignored files, including any
/// path that only a repository's `mxv.toml` declares disposable, so the
/// archive clause counts those paths too.
pub(super) fn last_line(
    repairs: &Repairs,
    picked: &[&Candidate],
    archived: &[(&Candidate, &Why)],
) -> String {
    let mut clauses = repairs.yes_clauses();
    let names: Vec<&str> = picked.iter().copied().map(name_of).collect();
    if let Some(whose) = workspaces(&names) {
        let count = picked
            .iter()
            .map(|candidate| from_manifest(&candidate.paths).len())
            .sum();
        let paths =
            declared_paths(count).map_or_else(String::new, |paths| format!(", including {paths}"));
        clauses.push((
            format!("deletes the disposable directories of {whose}{paths}"),
            "Delete them?",
        ));
    }
    let names: Vec<&str> = archived
        .iter()
        .map(|(candidate, _)| name_of(candidate))
        .collect();
    if let Some(whose) = workspaces(&names) {
        let count = archived
            .iter()
            .map(|(candidate, _)| from_manifest(&candidate.paths).len())
            .sum();
        let paths =
            declared_paths(count).map_or_else(String::new, |paths| format!(" and deletes {paths}"));
        let asks = if names.len() == 1 {
            "Archive it?"
        } else {
            "Archive them?"
        };
        clauses.push((format!("archives {whose}{paths}"), asks));
    }
    let asks = match clauses.as_slice() {
        [(_, asks)] => *asks,
        _ => "Go on?",
    };
    let clauses: Vec<String> = clauses.into_iter().map(|(clause, _)| clause).collect();
    a_yes(&clauses, asks)
}

/// Returns the name of the workspace of `candidate`.
fn name_of(candidate: &Candidate) -> &str {
    candidate.workspace.name.as_str()
}

/// Returns the one workspace of `names` by its name, or the number of several,
/// or `None` for none.
fn workspaces(names: &[&str]) -> Option<String> {
    match names {
        [] => None,
        [name] => Some(format!("the workspace {name}")),
        _ => Some(workspaces_text(names.len())),
    }
}
