//! The text of a restore's result, with each name that a repository or the
//! file system chose as [`printable`] shows it.

use std::fmt;
use std::path::Path;

use multiverse::{in_quotes, printable};

use super::super::restore_result::{PutBackRow, RestoreResult};
use super::super::{and_list, counted};
use super::shown;
use crate::command;
use crate::rows::{LifecycleState, left_directory};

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

/// The warnings of [`PutBackRow::write_submodules`], for a test.
#[cfg(test)]
pub(super) struct Submodules<'a>(pub(super) &'a PutBackRow);

#[cfg(test)]
impl fmt::Display for Submodules<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_submodules(formatter)
    }
}
