//! When `mxv archive` asks a question, and the words of each question.

use std::path::PathBuf;

use multiverse::{ArchivePlan, DisposableSet, WorkspaceName, in_quotes, printable};

use super::result::IgnoredRow;
use super::{and_list, counted, volumes_clause};
use crate::calls;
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

/// Returns the question that an archive of `plan` asks, which stops the units
/// `running` and deletes the docker volumes `volumes`.
pub(super) fn question(plan: &ArchivePlan, running: &[String], volumes: &[String]) -> String {
    let ignored = IgnoredRow::planned(plan);
    let facts = Facts {
        path: plan.removal.workspace.path.clone(),
        // With `--force`, `lost` holds the declared paths too, which an archive
        // could keep.
        lost: plan
            .lost
            .iter()
            .filter(|item| !plan.removal.manifest.contains(item))
            .cloned()
            .collect(),
        volumes: volumes.to_vec(),
        declared: plan.removal.manifest.clone(),
        warnings: plan.warnings.clone(),
        running: running.to_vec(),
        uncommitted: plan
            .uncommitted
            .iter()
            .filter(|work| !work.changes.is_empty())
            .map(|work| work.folder.clone())
            .collect(),
        ignored: ignored.iter().map(|row| row.paths.len()).sum(),
        ignoring: ignored.into_iter().map(|row| row.folder).collect(),
    };
    facts.question(&plan.removal.workspace.name)
}

/// What the question of an archive names.
struct Facts {
    /// The workspace's directory.
    path: PathBuf,
    /// What the archive loses with `--force` because no archive can keep it,
    /// such as a paused merge or a repository that git does not track.
    lost: Vec<String>,
    /// The docker volumes that it deletes.
    volumes: Vec<String>,
    /// The paths that it deletes and that only a repository's `mxv.toml`
    /// declares disposable.
    declared: Vec<String>,
    /// Its warnings, most of which name what a restore does not bring back as it
    /// was.
    warnings: Vec<String>,
    /// The units that it stops.
    running: Vec<String>,
    /// The folder of each checkout whose uncommitted work it keeps.
    uncommitted: Vec<String>,
    /// How many ignored files it keeps.
    ignored: usize,
    /// The folder of each checkout that holds such a file.
    ignoring: Vec<String>,
}

impl Facts {
    /// Returns the question of the archive of the workspace `name`: what no
    /// restore undoes first, and what a restore puts back last. Each line of a
    /// group is one item, so no name in it can start a group of its own.
    fn question(&self, name: &WorkspaceName) -> String {
        let warnings = self.warnings.iter().map(|warning| printable(warning));
        let stops = (!self.running.is_empty()).then(|| self.running.join(", "));
        let keeps = format!(
            "Keeps, and {} puts back",
            calls::ticked(&calls::restore(name.as_str()))
        );
        let groups = [
            ("Deletes for good", self.deleted()),
            ("Warnings", warnings.collect()),
            ("Stops", stops.into_iter().collect()),
            (keeps.as_str(), self.kept()),
        ];
        let mut text = format!(
            "Archive the workspace {name} and delete {}?\n",
            crate::question::seen(&self.path)
        );
        for (heading, items) in groups.iter().filter(|(_, items)| !items.is_empty()) {
            text.push_str(&format!("\n{heading}\n  {}\n", items.join("\n  ")));
        }
        let mut does = format!("archives the workspace {name}");
        let counts = self.deleted_in_short();
        if !counts.is_empty() {
            does.push_str(&format!(" and deletes {}", and_list(&counts)));
        }
        format!("{text}\n{}", a_yes(&[does], "Archive it?"))
    }

    /// Returns what the archive deletes and no restore brings back.
    fn deleted(&self) -> Vec<String> {
        let mut items = Vec::new();
        if !self.lost.is_empty() {
            let lost = all_in_quotes(&self.lost);
            items.push(format!("{lost}, which the archive cannot keep"));
        }
        if !self.volumes.is_empty() {
            let volumes = all_in_quotes(&self.volumes);
            items.push(if self.volumes.len() == 1 {
                format!("the docker volume {volumes}, with its data")
            } else {
                format!("the docker volumes {volumes}, with their data")
            });
        }
        if !self.declared.is_empty() {
            let declared = all_in_quotes(&self.declared);
            items.push(format!(
                "{declared}, which only the repository's mxv.toml declares disposable"
            ));
        }
        items
    }

    /// Returns how many things of each kind [`deleted`](Self::deleted) names,
    /// for the last line, which stays on the screen below a long list.
    fn deleted_in_short(&self) -> Vec<String> {
        let mut counts = Vec::new();
        if !self.lost.is_empty() {
            let things = counted(self.lost.len(), "thing", "things");
            counts.push(format!("{things} that the archive cannot keep"));
        }
        if !self.volumes.is_empty() {
            counts.push(counted(
                self.volumes.len(),
                "docker volume with its data",
                "docker volumes with their data",
            ));
        }
        counts.extend(declared_paths(self.declared.len()));
        counts
    }

    /// Returns what the archive keeps and a restore puts back.
    fn kept(&self) -> Vec<String> {
        let mut items = vec!["each checkout's commit".to_owned()];
        if !self.uncommitted.is_empty() {
            let folders = all_in_quotes(&self.uncommitted);
            items.push(format!("the uncommitted work of {folders}"));
        }
        if self.ignored > 0 {
            let folders = all_in_quotes(&self.ignoring);
            items.push(format!(
                "{} of {folders}, in a private file that only you can read",
                counted(self.ignored, "ignored file", "ignored files")
            ));
        }
        items
    }
}

/// Returns `texts`, each in quotation marks, joined as a sentence joins them.
fn all_in_quotes(texts: &[String]) -> String {
    let texts: Vec<String> = texts.iter().map(in_quotes).collect();
    and_list(&texts)
}

/// Returns the question of the finish of the archive of the workspace
/// `name`, which deletes the docker volumes `volumes`.
pub(super) fn finish_question(name: &WorkspaceName, volumes: &[String]) -> String {
    format!("Finish the archive of {name}?{}", volumes_clause(volumes))
}

#[cfg(test)]
mod tests;
