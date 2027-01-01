//! The short lines that the list and the questions print for the secrets that
//! each repository waits for.

use multiverse::{AskedSecret, printable};

use super::waits::Waits;

/// The line that says how far an approval of a task goes, because the approval
/// names neither the program of the task nor its arguments.
pub(super) const EVERY_RUN: &str = "an approval of a task covers every run of it, by anyone in the workspace and with any arguments";

/// The lines of several repositories.
#[derive(Debug, Default)]
pub(super) struct Entries {
    /// The lines of each repository, in order, without a space before them.
    pub(super) lines: Vec<Vec<String>>,
    /// The number of secrets that mxv would read.
    pub(super) secrets: usize,
}

impl Entries {
    /// Returns the lines of `waits`. The secrets of a repository with a task's
    /// secret end with [`EVERY_RUN`].
    pub(super) fn of(waits: &[Waits]) -> Self {
        let mut entries = Self::default();
        for waits in waits {
            let mut lines = Vec::new();
            for asked in waits.secrets() {
                lines.push(line(asked));
                entries.secrets = entries.secrets.saturating_add(1);
            }
            if waits.secrets().any(|asked| asked.consumer.task().is_some()) {
                lines.push(EVERY_RUN.to_owned());
            }
            entries.lines.push(lines);
        }
        entries
    }
}

/// Returns the line of `asked`, which names no value: its unit or task, its
/// variable and where the value comes from.
fn line(asked: &AskedSecret) -> String {
    format!(
        "{} reads {} from {}",
        asked.consumer,
        asked.variable,
        printable(&asked.source.granted_words())
    )
}
