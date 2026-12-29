//! When `mxv archive` asks a question, and the words of each question.

use multiverse::{ArchivePlan, DisposableSet, WorkspaceName, in_quotes, printable};

use super::result::IgnoredRow;
use super::{and_list, counted, volumes_clause};
use crate::question::ending::{a_yes, declared_paths};

/// Reports whether an archive of `plan`, which stops the units `running` and
/// deletes the docker volumes `volumes`, does something that `mxv restore`
/// does not undo or that the caller may not expect, so it asks first: it
/// deletes a path that only a repository's `mxv.toml` declares disposable and
/// that is not browser-test output, loses something with `--force`, deletes a
/// volume, stops a unit, or has a warning. What an archive keeps, such as
/// uncommitted work, ignored files and unpushed commits, needs no question,
/// because a restore writes it back. Declared browser-test output, a directory
/// that [`DisposableSet::test_output`] matches, needs none either, because the
/// next test run writes it again.
pub(super) fn must_ask(plan: &ArchivePlan, running: &[String], volumes: &[String]) -> bool {
    let output = DisposableSet::test_output();
    // An item is a checkout's folder and a path in it, such as `app: data/`.
    let asks_of = |item: &String| {
        !item
            .split_once(": ")
            .is_some_and(|(_, path)| output.matches(path))
    };
    plan.removal.manifest.iter().any(asks_of)
        || !(plan.lost.is_empty()
            && plan.warnings.is_empty()
            && running.is_empty()
            && volumes.is_empty())
}

/// Returns the question that an archive of `plan` asks.
pub(super) fn question(plan: &ArchivePlan, running: &[String], volumes: &[String]) -> String {
    let workspace = &plan.removal.workspace;
    let mut text = format!(
        "Archive the workspace {}? It keeps each checkout's commit in a pin and deletes {}.",
        workspace.name,
        crate::question::seen(&workspace.path)
    );
    if !running.is_empty() {
        text.push_str(&format!(" It stops {}.", running.join(", ")));
    }
    if !plan.removal.manifest.is_empty() {
        text.push_str(&format!(
            " It deletes {}, which only the repository's mxv.toml declares disposable.",
            crate::question::listed(&plan.removal.manifest)
        ));
    }
    let uncommitted: Vec<String> = plan
        .uncommitted
        .iter()
        .filter(|work| !work.changes.is_empty())
        .map(|work| in_quotes(&work.folder))
        .collect();
    if !uncommitted.is_empty() {
        text.push_str(&format!(
            " It keeps the uncommitted work of {} on pins, without a commit on any branch, and restore puts it back uncommitted.",
            uncommitted.join(", ")
        ));
    }
    let ignored = IgnoredRow::planned(plan);
    if !ignored.is_empty() {
        let count: usize = ignored.iter().map(|row| row.paths.len()).sum();
        let folders: Vec<String> = ignored.iter().map(|row| in_quotes(&row.folder)).collect();
        text.push_str(&format!(
            " It keeps {} of {} in a private file that only you can read, and restore writes them back.",
            counted(count, "ignored file", "ignored files"),
            and_list(&folders)
        ));
    }
    if !plan.lost.is_empty() {
        text.push_str(&format!(
            " It loses {}.",
            crate::question::listed(&plan.lost)
        ));
    }
    for warning in &plan.warnings {
        text.push_str(&format!(" Warning: {}.", printable(warning)));
    }
    text.push_str(&volumes_clause(volumes));
    let paths = declared_paths(plan.removal.manifest.len())
        .map_or_else(String::new, |paths| format!(" and deletes {paths}"));
    let does = format!("archives the workspace {}{paths}", workspace.name);
    format!("{text}\n{}", a_yes(&[does], "Archive it?"))
}

/// Returns the question of the finish of the archive of the workspace
/// `name`, which deletes the docker volumes `volumes`.
pub(super) fn finish_question(name: &WorkspaceName, volumes: &[String]) -> String {
    format!("Finish the archive of {name}?{}", volumes_clause(volumes))
}
