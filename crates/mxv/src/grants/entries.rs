//! The short lines that the list, the questions and the refusal print for what
//! each set of repositories waits for: one for each unit that would leave the
//! sandbox, then one for each secret, then one for each write.

use multiverse::phase::GrantPlace;
use multiverse::{AskedSecret, in_quotes, printable};

use super::waits::Waits;
use crate::archive::counted;

/// The line that says how far an approval of a task goes, because the approval
/// names neither the program of the task nor its arguments.
pub(super) const EVERY_RUN: &str = "an approval of a task covers every run of it, by anyone in the workspace and with any arguments";

/// The lines of several sets of repositories.
#[derive(Debug, Default)]
pub(super) struct Entries {
    /// The lines of each set, in order, without a space before them.
    pub(super) lines: Vec<Vec<String>>,
    /// The number of secrets that mxv would read, each counted once.
    pub(super) secrets: usize,
    /// The number of secrets that units would receive without a line that says
    /// where mxv reads them.
    pub(super) receives: usize,
    /// The number of writes.
    pub(super) writes: usize,
}

impl Entries {
    /// Returns the lines of `waits`. A secret that an earlier set has too stands
    /// there alone, and the later set gives the number of them for each unit. The
    /// secrets of a set with a task's secret end with [`EVERY_RUN`].
    pub(super) fn of(waits: &[Waits]) -> Self {
        let mut entries = Self::default();
        // Each secret with a line, and the name of the set that has it.
        let mut listed: Vec<(&AskedSecret, &str)> = Vec::new();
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
            let mut above: Vec<(&str, Vec<(String, usize)>)> = Vec::new();
            let mut added = Vec::new();
            for asked in waits.secrets() {
                let before = listed.iter().find(|(secret, _)| shared(secret, asked));
                let Some((_, name)) = before else {
                    lines.push(line(asked, waits.reads_outside(asked)));
                    added.push((asked, waits.repository()));
                    continue;
                };
                if !above.iter().any(|(set, _)| set == name) {
                    above.push((name, Vec::new()));
                }
                let units = above.iter_mut().filter(|(set, _)| set == name);
                let marked = marked(asked, waits.reads_outside(asked));
                for (_, units) in units {
                    match units.iter_mut().find(|(unit, _)| *unit == marked) {
                        Some((_, count)) => *count = count.saturating_add(1),
                        None => units.push((marked.clone(), 1)),
                    }
                }
            }
            lines.extend(above.iter().map(|(name, units)| listed_above(name, units)));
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
            listed.extend(added);
            entries.lines.push(lines);
        }
        entries.secrets = listed.len();
        entries
    }
}

/// Reports whether `asked`, of one set of repositories, is the secret `listed`
/// of another: the same unit of the same checkout reads the same reference
/// into the same variable, and needs it or not. Units of two workspace manifests,
/// and units whose checkout is not known, are different ones.
fn shared(listed: &AskedSecret, asked: &AskedSecret) -> bool {
    matches!(asked.from, Some(GrantPlace::Checkout(_)))
        && listed.same_read(asked)
        && listed.required == asked.required
}

/// Returns the unit that reads `asked`, with a mark when it runs `outside` the
/// sandbox.
fn marked(asked: &AskedSecret, outside: bool) -> String {
    let mark = if outside { ", outside the sandbox" } else { "" };
    format!("{}{mark}", asked.consumer)
}

/// Returns the unit that reads `asked` and the word `reads`, with a mark when
/// the unit runs `outside` the sandbox.
pub(super) fn reads(asked: &AskedSecret, outside: bool) -> String {
    let comma = if outside { "," } else { "" };
    format!("{}{comma} reads", marked(asked, outside))
}

/// Returns the line of the secrets that stand above for the repositories
/// `name`, with each unit that reads some of them, marked, and their number.
fn listed_above(name: &str, units: &[(String, usize)]) -> String {
    let count = units.iter().map(|(_, count)| count).sum();
    let units: Vec<String> = units
        .iter()
        .map(|(unit, count)| format!("{count} for {unit}"))
        .collect();
    format!(
        "and the {} listed above for {}: {}",
        counted(count, "secret", "secrets"),
        in_quotes(name),
        units.join("; ")
    )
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
