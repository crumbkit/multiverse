//! The text of an archive's result, with each name that a repository or the
//! file system chose as [`printable`] shows it. The JSON keeps the names
//! raw. The module below holds the text of a restore's result.

use std::fmt;

use multiverse::{KEPT_NAMESPACE, in_quotes, printable};

use super::result::{ArchiveResult, DisposableRow, IgnoredRow, KeptRow};
use super::{and_list, counted};
use crate::calls;
use crate::rows::LifecycleState;
use crate::units::Size;

mod restored;
#[cfg(test)]
mod tests;

#[cfg(test)]
use restored::Submodules;

impl KeptRow {
    /// Writes the sentences of this row, with `keeps` as the verb, such
    /// as `would keep`.
    fn write(&self, formatter: &mut fmt::Formatter<'_>, keeps: &str) -> fmt::Result {
        let folder = in_quotes(&self.folder);
        if !self.changes.is_empty() {
            write!(
                formatter,
                "mxv {keeps} the staged and unstaged changes of {folder}, {}, as uncommitted work that restore brings back.",
                counted(self.changes.len(), "file", "files")
            )?;
            match self.branch.as_deref().map(in_quotes) {
                Some(branch) => writeln!(formatter, " The branch {branch} stays where it is.")?,
                None => writeln!(formatter)?,
            }
        }
        for path in &self.untracked {
            let what = if path.ends_with('/') {
                "directory"
            } else {
                "file"
            };
            writeln!(
                formatter,
                "mxv {keeps} the untracked {what} {} with the uncommitted work.",
                in_quotes(&format!("{}/{path}", self.folder))
            )?;
        }
        if self.uncommitted && self.changes.is_empty() && self.untracked.is_empty() {
            writeln!(
                formatter,
                "mxv {keeps} the uncommitted work of {folder}, which restore brings back."
            )?;
        }
        if self.stashes > 0 {
            writeln!(
                formatter,
                "mxv {keeps} {} of {folder}.",
                counted(self.stashes, "stash", "stashes")
            )?;
        }
        for branch in shown(&self.branches) {
            writeln!(
                formatter,
                "mxv {keeps} the local branch {branch} of {folder}."
            )?;
        }
        for tag in shown(&self.tags) {
            writeln!(
                formatter,
                "mxv {keeps} the tag {tag} of {folder}, which origin does not hold."
            )?;
        }
        for name in &self.worktree {
            writeln!(
                formatter,
                "mxv {keeps} the per-worktree reference {} of {folder}.",
                in_quotes(&format!("refs/worktree/{name}"))
            )?;
        }
        if !self.orphans.is_empty() {
            let orphans: Vec<String> = self
                .orphans
                .iter()
                .map(|commit| printable(commit))
                .collect();
            let references: Vec<String> = (orphans.iter())
                .map(|commit| format!("{KEPT_NAMESPACE}{commit}"))
                .collect();
            writeln!(
                formatter,
                "mxv {keeps} {} of {folder} that no branch reaches, {}, as {} after restore.",
                counted(self.orphans.len(), "commit", "commits"),
                orphans.join(", "),
                and_list(&references)
            )?;
        }
        Ok(())
    }
}

impl IgnoredRow {
    /// Writes the sentence of this row, with `keeps` as the verb, such as
    /// `would keep`.
    fn write(&self, formatter: &mut fmt::Formatter<'_>, keeps: &str) -> fmt::Result {
        writeln!(
            formatter,
            "mxv {keeps} {} of {}, {} in all, in a private file that only you can read: {}.",
            counted(self.paths.len(), "ignored file", "ignored files"),
            in_quotes(&self.folder),
            Size(self.bytes),
            shown(&self.paths).join(", ")
        )
    }
}

impl DisposableRow {
    /// Writes the one sentence that names every row of `rows`, with
    /// `deletes` as the verb, such as `would delete`.
    fn write_all(rows: &[Self], formatter: &mut fmt::Formatter<'_>, deletes: &str) -> fmt::Result {
        if rows.is_empty() {
            return Ok(());
        }
        let named: Vec<String> = rows
            .iter()
            .map(|row| format!("{} ({})", in_quotes(&row.named()), Size(row.bytes)))
            .collect();
        let noun = if rows.len() == 1 {
            "directory"
        } else {
            "directories"
        };
        writeln!(
            formatter,
            "mxv {deletes} the disposable {noun} {}.",
            and_list(&named)
        )
    }
}

impl fmt::Display for ArchiveResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.state == LifecycleState::Unchanged {
            let restore = calls::restore(&self.name);
            write!(
                formatter,
                "The workspace {} is already archived, so there is nothing to do. ",
                printable(&self.name)
            )?;
            return if self.marked {
                writeln!(
                    formatter,
                    "A restore of it stopped, and {} names what the next one first deletes of what that one made; to bring the workspace back, {}.",
                    calls::ticked(&calls::dry_run(restore.clone())),
                    calls::left_to_person(
                        &restore,
                        "that, with files that you changed there since, and then the archive once the workspace is back"
                    )
                )
            } else {
                writeln!(formatter, "{} brings it back.", calls::ticked(&restore))
            };
        }
        let (archived, stops, deletes, loses, keeps, is) = if self.planned {
            (
                "would archive",
                "would stop",
                "would delete",
                "would lose",
                "would keep",
                "would stay",
            )
        } else {
            ("archived", "stopped", "deleted", "lost", "kept", "stays")
        };
        writeln!(
            formatter,
            "mxv {archived} the workspace {}.",
            printable(&self.name)
        )?;
        for warning in self.warnings.iter().map(|warning| printable(warning)) {
            writeln!(formatter, "Warning: {warning}.")?;
        }
        for process in shown(&self.stopped) {
            writeln!(formatter, "mxv {stops} the unit {process}.")?;
        }
        for row in &self.kept {
            row.write(formatter, keeps)?;
        }
        for row in &self.ignored {
            row.write(formatter, keeps)?;
        }
        for path in shown(&self.lost) {
            writeln!(formatter, "mxv {loses} {path}.")?;
        }
        DisposableRow::write_all(&self.disposable, formatter, deletes)?;
        for entry in shown(&self.late) {
            writeln!(
                formatter,
                "mxv deleted {entry}, which was written into a disposable directory after mxv measured it."
            )?;
        }
        for volume in shown(&self.volumes) {
            writeln!(formatter, "mxv {deletes} the docker volume {volume}.")?;
        }
        for path in shown(&self.root_files) {
            writeln!(formatter, "mxv {keeps} the file {path} in the archive.")?;
        }
        for pin in &self.pins {
            writeln!(
                formatter,
                "The commit {} of {} {is} in {} as {}.",
                pin.commit,
                in_quotes(&pin.folder),
                in_quotes(&pin.repository),
                in_quotes(&pin.reference)
            )?;
        }
        for commit in &self.local_only {
            writeln!(
                formatter,
                "The commit {} exists only on this machine.",
                in_quotes(&commit)
            )?;
        }
        let restore = calls::ticked(&calls::restore(&self.name));
        writeln!(formatter, "{restore} brings the workspace back.")?;
        if let Some(to) = self.earlier_archive.as_deref().map(printable) {
            let name = printable(&self.name);
            if self.planned {
                writeln!(
                    formatter,
                    "mxv would give the earlier archive of {name} the name {to}."
                )?;
            } else {
                writeln!(formatter, "The earlier archive of {name} is now {to}.")?;
            }
        }
        match self.would_ask {
            Some(true) => writeln!(
                formatter,
                "Without --dry-run, the command asks a question before it archives the workspace."
            )?,
            Some(false) => writeln!(
                formatter,
                "Without --dry-run, the command archives the workspace and asks no question."
            )?,
            None => {}
        }
        if let Some(with_yes) = &self.with_yes {
            write!(formatter, "{with_yes}")?;
        }
        if let Some(dir) = self.cd.as_deref().map(in_quotes) {
            write!(
                formatter,
                "The current directory was inside the workspace. Change to {dir}."
            )?;
        }
        Ok(())
    }
}

/// Returns each of `texts` as [`in_quotes`] shows it.
fn shown(texts: &[String]) -> Vec<String> {
    texts.iter().map(in_quotes).collect()
}
