//! The short lines that the list, the questions and the refusal print for what
//! each repository waits for: one for each unit that would leave the
//! sandbox, then one for each secret, then one for each write.

use multiverse::{AskedSecret, in_quotes, printable};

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
    /// The number of secrets that units would receive without a line that says
    /// where mxv reads them.
    pub(super) receives: usize,
    /// The number of writes.
    pub(super) writes: usize,
}

impl Entries {
    /// Returns the lines of `waits`. The secrets of a repository with a task's
    /// secret end with [`EVERY_RUN`].
    pub(super) fn of(waits: &[Waits]) -> Self {
        let mut entries = Self::default();
        for waits in waits {
            let units = waits.asked_units();
            let leaves = units.iter().filter(|unit| unit.outside);
            let mut lines: Vec<String> = leaves
                .map(|unit| {
                    format!(
                        "{} would run outside the sandbox, with everything your account can reach",
                        unit.unit
                    )
                })
                .collect();
            for asked in waits.secrets() {
                lines.push(line(asked, waits.reads_outside(asked)));
                entries.secrets = entries.secrets.saturating_add(1);
            }
            if waits.secrets().any(|asked| asked.consumer.task().is_some()) {
                lines.push(EVERY_RUN.to_owned());
            }
            for unit in &units {
                for name in waits.received(unit) {
                    lines.push(format!("{} receives the secret {name}", unit.unit));
                    entries.receives = entries.receives.saturating_add(1);
                }
            }
            for unit in &units {
                for write in &unit.writes {
                    lines.push(format!(
                        "{} writes {}, {}",
                        unit.unit,
                        in_quotes(&write.path),
                        write.reason.words()
                    ));
                    entries.writes = entries.writes.saturating_add(1);
                }
            }
            entries.lines.push(lines);
        }
        entries
    }
}

/// Returns the unit or task that reads `asked` and the word `reads`, with a mark
/// when it runs `outside` the sandbox.
fn reads(asked: &AskedSecret, outside: bool) -> String {
    let mark = if outside {
        ", outside the sandbox,"
    } else {
        ""
    };
    format!("{}{mark} reads", asked.consumer)
}

/// Returns the line of `asked`, which names no value: its unit or task, whether
/// that runs `outside` the sandbox, its variable and where the value comes from.
/// The unit, the task and the variable are validated names.
fn line(asked: &AskedSecret, outside: bool) -> String {
    format!(
        "{} {} from {}",
        reads(asked, outside),
        asked.variable,
        printable(&asked.source.granted_words())
    )
}
