//! The units and tasks of a question about permissions and secrets, as its last
//! lines name them.

use super::waits::Waits;
use crate::archive::counted;
use crate::question::ending::{self, Screen};

/// The units and tasks of a question, one for each grant entry that a yes
/// writes.
#[derive(Default)]
pub(super) struct Units {
    /// The units that run outside the sandbox.
    outside: Vec<String>,
    /// The tasks, which all run outside the sandbox.
    tasks: Vec<String>,
    /// The other units.
    inside: Vec<String>,
    /// How many of `outside` the yes itself lets leave the sandbox.
    leave: usize,
}

impl Units {
    /// Returns these units with those of `waits` that ask for a permission or
    /// a secret, each with `of` after its name.
    pub(super) fn with(mut self, waits: &Waits, of: &str) -> Self {
        for entry in waits.units() {
            let unit = &entry.consumer;
            let reads = match entry.secrets {
                0 => String::new(),
                count => format!(", reads {}", counted(count, "secret", "secrets")),
            };
            if unit.task().is_some() {
                self.tasks
                    .push(format!("{unit}{of}, outside the sandbox{reads}"));
            } else if entry.outside {
                self.outside
                    .push(format!("{unit}{of}, outside the sandbox{reads}"));
                self.leave = self.leave.saturating_add(usize::from(entry.leaves));
            } else {
                self.inside
                    .push(format!("{unit}{of}, in the sandbox{reads}"));
            }
        }
        self
    }

    /// Returns the ending at `screen` of the question that asks with `asks`
    /// and lists `secrets` secrets: the units outside the sandbox before the
    /// tasks and the others, their number and that of the secrets. It is `asks` alone when no
    /// unit runs outside the sandbox and none asks for a secret. It says that
    /// the units `would run` there only when this yes lets each of them.
    pub(super) fn ending(self, screen: Screen, secrets: usize, asks: &str) -> String {
        let outside = self.outside.len();
        let verb = match outside {
            _ if self.leave == outside => "would run",
            1 => "runs",
            _ => "run",
        };
        let tasks = self.tasks.len();
        let units = outside.saturating_add(self.inside.len());
        let mut entries = self.outside;
        entries.extend(self.tasks);
        entries.extend(self.inside);
        let total = entries.len();
        let out = format!(
            "{outside} of {} {verb} outside the sandbox",
            counted(units, "unit", "units")
        );
        let run = if tasks == 1 { "runs" } else { "run" };
        let task = format!(
            "{} {run} outside the sandbox",
            counted(tasks, "task", "tasks")
        );
        let read = format!(
            "yes lets mxv read {}",
            counted(secrets, "secret", "secrets")
        );
        let numbers = match (outside, secrets) {
            (0, 0) => return asks.to_owned(),
            // A task is in the question for its secrets alone.
            (0, _) if tasks > 0 => format!("{task}, and a {read}."),
            (_, _) if tasks > 0 => format!("{out}, {task}, and a {read}."),
            (_, 0) => format!("{out}."),
            (0, _) => format!("A {read}."),
            (_, _) => format!("{out}, and a {read}."),
        };
        let rest = |left: usize| {
            let more = ending::and_more(
                left,
                outside.saturating_add(tasks),
                total.saturating_sub(left),
            );
            format!("{more}, which the list above names")
        };
        ending::ending(screen, &entries, rest, &format!("{numbers}\n{asks}"))
    }
}
