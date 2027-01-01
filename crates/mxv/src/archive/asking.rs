//! When `mxv archive` asks a question, and the words of each question.

use std::path::PathBuf;

use multiverse::{ArchivePlan, ArchivePlanned, Mode, WorkspaceName, in_quotes, printable};

use super::options::options;
use super::outsider::outside_reason;
use super::{ArchiveArgs, and_list, archives, counted};
use crate::calls;
use crate::environment::Environment;
use crate::processes;
use crate::question::ending::{a_yes, declared_paths};
use crate::verbs::configured;

/// Reports whether `mxv archive --workspace NAME` would run now without a
/// question, for a refused removal that offers archiving. It changes nothing
/// and takes no lock.
pub(crate) fn can_archive_unasked(environment: &Environment, name: &WorkspaceName) -> bool {
    let check = || -> Result<bool, crumbkit::Error> {
        let args = ArchiveArgs {
            unattended: false,
            ..ArchiveArgs::unattended(name.as_str())
        };
        let options = options(environment, name, &args)?;
        let planned = configured(environment)?
            .plan_archive(&archives(environment)?, name, options, Mode::DryRun)
            .map_err(crate::failures::MxvFailure::from)?;
        let ArchivePlanned::Ready(plan) = planned else {
            return Ok(false);
        };
        let workspace = &plan.removal.workspace;
        let running = processes::running(environment, workspace)?;
        let outside = outside_reason(workspace).map_err(crate::failures::MxvFailure::from)?;
        Ok(outside.is_none() && !must_ask(&plan, &running))
    };
    check().unwrap_or(false)
}

/// Reports whether an archive of `plan`, which stops the units `running`,
/// does something that `mxv restore` does not undo or that the caller may
/// not expect, so it asks first: it deletes a path that only a repository's
/// `mxv.toml` declares disposable, loses something with `--force`, stops a
/// unit, or has a warning. What an archive keeps, such as uncommitted work and
/// unpushed commits, needs no question, because a restore writes it back.
pub(super) fn must_ask(plan: &ArchivePlan, running: &[String]) -> bool {
    !(plan.removal.manifest.is_empty()
        && plan.lost.is_empty()
        && plan.warnings.is_empty()
        && running.is_empty())
}

/// Returns the question that an archive of `plan` asks, which stops the units
/// `running`.
pub(super) fn question(plan: &ArchivePlan, running: &[String]) -> String {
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
        declared: plan.removal.manifest.clone(),
        warnings: plan.warnings.clone(),
        running: running.to_vec(),
        uncommitted: plan
            .uncommitted
            .iter()
            .filter(|work| !work.changes.is_empty())
            .map(|work| work.folder.clone())
            .collect(),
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
            "Archive the workspace {name} and delete {}? (Gitignored files are not archived.)\n",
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
        items
    }
}

/// Returns `texts`, each in quotation marks, joined as a sentence joins them.
fn all_in_quotes(texts: &[String]) -> String {
    let texts: Vec<String> = texts.iter().map(in_quotes).collect();
    and_list(&texts)
}

#[cfg(test)]
mod tests;
