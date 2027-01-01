//! The short summary of a question that is longer than a screen: the tasks and
//! the number of secrets.

use super::entries::Entries;
use super::waits::Waits;
use super::{and_list, called};
use crate::archive::counted;
use crate::question::ending::{self, Screen, most_of};

/// The units and tasks of a question, one for each secret-grant consumer.
#[derive(Default)]
pub(super) struct Units {
    /// The units that ask to read secrets.
    units: Vec<String>,
    /// The tasks that ask to read secrets.
    tasks: Vec<String>,
}

impl Units {
    /// Returns the units and tasks of `repositories` that ask for a secret,
    /// each with the name of its repository when there are several.
    pub(super) fn of(repositories: &[Waits]) -> Self {
        let mut units = Self::default();
        for waits in repositories {
            let of = if repositories.len() > 1 {
                format!(" of {}", called(waits.grants(), &ending::brief))
            } else {
                String::new()
            };
            for consumer in waits.consumers() {
                let name = format!("{consumer}{of}");
                if consumer.task().is_some() {
                    units.tasks.push(name);
                } else {
                    units.units.push(name);
                }
            }
        }
        units
    }

    /// Returns the most names that a line of the summary holds.
    pub(super) fn most(&self) -> usize {
        most_of(self.units.len()).max(most_of(self.tasks.len()))
    }

    /// Returns the summary at `screen`, with at most `shown` names in a line
    /// and the numbers of `entries`.
    pub(super) fn summary(&self, screen: Screen, entries: &Entries, shown: usize) -> String {
        let mut lines = Vec::new();
        if !self.units.is_empty() {
            lines.push(format!(
                "{}{}",
                counted(self.units.len(), "unit", "units"),
                named(&self.units, shown)
            ));
        }
        if !self.tasks.is_empty() {
            lines.push(format!(
                "{}{}",
                counted(self.tasks.len(), "task", "tasks"),
                named(&self.tasks, shown)
            ));
        }
        if entries.secrets > 0 {
            lines.push(format!(
                "a yes lets mxv read {}",
                counted(entries.secrets, "secret", "secrets")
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
