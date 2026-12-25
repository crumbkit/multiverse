//! The text of an archive's and a restore's results, with each name that a
//! repository or the file system chose as [`printable`] shows it. The JSON
//! keeps the names raw.

use std::fmt;
use std::path::Path;

use multiverse::{KEPT_NAMESPACE, in_quotes, printable};

use super::restore_result::{PutBackRow, RestoreResult};
use super::result::{ArchiveResult, DisposableRow, IgnoredRow, KeptRow};
use super::{and_list, counted};
use crate::calls;
use crate::command;
use crate::rows::{LifecycleState, left_directory};
use crate::units::Size;

#[cfg(test)]
mod tests;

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
            .map(|row| {
                format!(
                    "{} ({})",
                    in_quotes(&format!("{}/{}", row.folder, row.path)),
                    Size(row.bytes)
                )
            })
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
        for warning in self.warnings.iter().map(|warning| printable(warning)) {
            writeln!(formatter, "Warning: {warning}.")?;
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
        writeln!(
            formatter,
            "mxv {archived} the workspace {}.",
            printable(&self.name)
        )?;
        let restore = calls::ticked(&calls::restore(&self.name));
        writeln!(formatter, "{restore} brings it back.")?;
        if let Some(dir) = self.cd.as_deref().map(in_quotes) {
            write!(
                formatter,
                "The current directory was inside the workspace. Change to {dir}."
            )?;
        }
        Ok(())
    }
}

impl PutBackRow {
    /// Writes the sentences of this row, with `puts` as the verb, such as
    /// `would put`.
    fn write(&self, formatter: &mut fmt::Formatter<'_>, puts: &str) -> fmt::Result {
        let folder = in_quotes(&self.folder);
        if self.uncommitted {
            let parts: Vec<String> = [
                (self.staged, "staged file", "staged files"),
                (self.unstaged, "unstaged file", "unstaged files"),
                (self.untracked, "untracked file", "untracked files"),
            ]
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, one, many)| counted(count, one, many))
            .collect();
            if parts.is_empty() {
                writeln!(
                    formatter,
                    "mxv {puts} back the uncommitted work of {folder}."
                )?;
            } else {
                writeln!(
                    formatter,
                    "mxv {puts} back the uncommitted work of {folder}: {}.",
                    and_list(&parts)
                )?;
            }
        }
        if self.stashes > 0 {
            writeln!(
                formatter,
                "mxv {puts} back {} of {folder}.",
                counted(self.stashes, "stash", "stashes")
            )?;
        }
        let mut references: Vec<String> = self
            .branches
            .iter()
            .map(|branch| format!("the local branch {}", in_quotes(branch)))
            .collect();
        let tags = self
            .tags
            .iter()
            .map(|tag| format!("the tag {}", in_quotes(tag)));
        references.extend(tags);
        references.extend(self.worktree.iter().map(|name| {
            format!(
                "the per-worktree reference {}",
                in_quotes(&format!("refs/worktree/{name}"))
            )
        }));
        if !references.is_empty() {
            writeln!(
                formatter,
                "mxv {puts} back {} of {folder}.",
                and_list(&references)
            )?;
        }
        if !self.kept.is_empty() {
            writeln!(
                formatter,
                "mxv {puts} back {} of {folder} as {}.",
                counted(self.kept.len(), "commit", "commits"),
                and_list(&shown(&self.kept))
            )?;
        }
        if !self.ignored.is_empty() {
            writeln!(
                formatter,
                "mxv {puts} back {} of {folder}: {}.",
                counted(self.ignored.len(), "ignored file", "ignored files"),
                shown(&self.ignored).join(", ")
            )?;
        }
        Ok(())
    }
}

impl PutBackRow {
    /// Writes a warning for each submodule that comes back uninitialised.
    fn write_submodules(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for submodule in shown(&self.submodules) {
            writeln!(
                formatter,
                "Warning: the submodule {submodule} of {} comes back uninitialised. {} initialises it.",
                in_quotes(&self.folder),
                command::git_in(
                    Path::new(&self.path),
                    &[&"submodule", &"update", &"--init"],
                    "",
                    "submodule update --init"
                )
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for RestoreResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = printable(&self.name);
        if self.state == LifecycleState::Unchanged {
            for warning in self.warnings.iter().map(|warning| printable(warning)) {
                writeln!(formatter, "Warning: {warning}.")?;
            }
            // Without a stale archive, the workspace of the name may be one
            // that `mxv new` made after the archive was deleted.
            if !self.stale {
                return writeln!(
                    formatter,
                    "A workspace named {name} exists and no archive of it is left, so there is nothing to do."
                );
            }
            let deleted = if self.planned {
                "would delete"
            } else {
                "deleted"
            };
            writeln!(
                formatter,
                "mxv {deleted} the archive record of {name} that an earlier restore left, with its pins {}.",
                and_list(&shown(&self.stale_pins))
            )?;
            return writeln!(
                formatter,
                "The workspace {name} is already restored, so there is nothing to do."
            );
        }
        // The warning of a dry run names the directory.
        if let Some(path) = self.directory_deleted.as_ref().filter(|_| !self.planned) {
            writeln!(formatter, "mxv deleted {}.", left_directory(path))?;
        }
        for warning in self.warnings.iter().map(|warning| printable(warning)) {
            writeln!(formatter, "Warning: {warning}.")?;
        }
        let (restored, gives, clones, puts) = if self.planned {
            ("would restore", "would give", "would clone", "would put")
        } else {
            ("restored", "gave", "cloned", "put")
        };
        for folder in shown(&self.missing_mirrors) {
            writeln!(formatter, "mxv {clones} the mirror of {folder} again.")?;
        }
        for checkout in &self.checkouts {
            let place = checkout.branch.as_ref().map_or_else(
                || format!("detached at {}", checkout.commit),
                |branch| format!("on {} at {}", in_quotes(branch), checkout.commit),
            );
            let path = in_quotes(&checkout.path);
            writeln!(formatter, "The checkout {path} is {place}.")?;
        }
        for row in &self.put_back {
            row.write(formatter, puts)?;
        }
        for path in shown(&self.lost) {
            writeln!(
                formatter,
                "mxv lost the ignored file {path}, because the archive's copy of it is missing or damaged."
            )?;
        }
        for row in &self.put_back {
            row.write_submodules(formatter)?;
        }
        let mut folders: Vec<&str> = Vec::new();
        for pin in &self.lost_pins {
            if !folders.contains(&pin.folder.as_str()) {
                folders.push(&pin.folder);
            }
        }
        for folder in folders {
            let what: Vec<String> = self
                .lost_pins
                .iter()
                .filter(|pin| pin.folder == folder)
                .map(|pin| printable(&pin.what))
                .collect();
            writeln!(
                formatter,
                "mxv lost what only the old mirror of {} held: {}.",
                in_quotes(folder),
                what.join("; ")
            )?;
        }
        for port in &self.ports {
            writeln!(
                formatter,
                "mxv {gives} {} the port {}, because {} is taken.",
                port.name, port.to, port.from
            )?;
        }
        write!(
            formatter,
            "mxv {restored} the workspace {name} at {}.",
            in_quotes(&self.path)
        )
    }
}

/// Returns each of `texts` as [`in_quotes`] shows it.
fn shown(texts: &[String]) -> Vec<String> {
    texts.iter().map(in_quotes).collect()
}

/// The warnings of [`PutBackRow::write_submodules`], for a test.
#[cfg(test)]
pub(super) struct Submodules<'a>(pub(super) &'a PutBackRow);

#[cfg(test)]
impl fmt::Display for Submodules<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_submodules(formatter)
    }
}
