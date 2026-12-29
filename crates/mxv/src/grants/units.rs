//! The short summary of a question that is longer than a screen: the units that
//! run outside the sandbox and the numbers of everything else.

use super::entries::Entries;
use super::waits::Waits;
use super::{and_list, called};
use crate::archive::counted;
use crate::question::ending::{self, Screen, most_of};

/// The units and tasks of a question, one for each grant entry that a yes
/// writes.
#[derive(Default)]
pub(super) struct Units {
    /// The units that run outside the sandbox.
    outside: Vec<String>,
    /// The tasks, which all run outside the sandbox.
    tasks: Vec<String>,
    /// The number of the other units.
    inside: usize,
    /// How many of `outside` the yes itself lets leave the sandbox.
    leave: usize,
}

impl Units {
    /// Returns the units and tasks of `repositories` that ask for a permission or
    /// a secret, each with the name of its repository when there are several.
    pub(super) fn of(repositories: &[Waits]) -> Self {
        let mut units = Self::default();
        for waits in repositories {
            let of = if repositories.len() > 1 {
                format!(" of {}", called(waits.grants(), &ending::brief))
            } else {
                String::new()
            };
            for entry in waits.outside_first() {
                let name = format!("{}{of}", entry.consumer);
                if entry.consumer.task().is_some() {
                    units.tasks.push(name);
                } else if entry.outside {
                    units.outside.push(name);
                    units.leave = units.leave.saturating_add(usize::from(entry.leaves));
                } else {
                    units.inside = units.inside.saturating_add(1);
                }
            }
        }
        units
    }

    /// Returns the most names that a line of the summary holds.
    pub(super) fn most(&self) -> usize {
        most_of(self.outside.len()).max(most_of(self.tasks.len()))
    }

    /// Returns the summary at `screen`, with at most `shown` names in a line and
    /// the numbers of `entries`. It says that the units `would run` outside the
    /// sandbox only when this yes lets each of them.
    pub(super) fn summary(&self, screen: Screen, entries: &Entries, shown: usize) -> String {
        let mut lines = Vec::new();
        let outside = self.outside.len();
        if outside > 0 {
            let verb = match outside {
                _ if self.leave == outside => "would run",
                1 => "runs",
                _ => "run",
            };
            let total = outside.saturating_add(self.inside);
            lines.push(format!(
                "{outside} of {} {verb} outside the sandbox{}",
                counted(total, "unit", "units"),
                named(&self.outside, shown)
            ));
        }
        let tasks = self.tasks.len();
        if tasks > 0 {
            let verb = if tasks == 1 { "runs" } else { "run" };
            lines.push(format!(
                "{} {verb} outside the sandbox{}",
                counted(tasks, "task", "tasks"),
                named(&self.tasks, shown)
            ));
        }
        if entries.secrets > 0 {
            lines.push(format!(
                "a yes lets mxv read {}",
                counted(entries.secrets, "secret", "secrets")
            ));
        }
        if entries.receives > 0 {
            lines.push(format!(
                "a yes lets units receive {}",
                counted(entries.receives, "secret", "secrets")
            ));
        }
        if entries.writes > 0 {
            lines.push(format!(
                "{} outside the build folders",
                counted(entries.writes, "write", "writes")
            ));
        }
        let lines: Vec<String> = lines
            .iter()
            .map(|line| ending::wrapped(screen, line, "  "))
            .collect();
        lines.join("\n")
    }
}

/// Returns `names` after a colon, or the first `shown` of them and how many more
/// there are.
fn named(names: &[String], shown: usize) -> String {
    let left = names.len().saturating_sub(shown);
    let first: Vec<&str> = names.iter().take(shown).map(String::as_str).collect();
    match (first.is_empty(), left) {
        (_, 0) => format!(": {}", and_list(names)),
        (true, _) => ", which the list above names".to_owned(),
        (false, left) => format!(
            ": {} and {left} more, which the list above names",
            first.join(", ")
        ),
    }
}
