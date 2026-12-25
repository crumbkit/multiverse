//! The units of a question about permissions and secrets, as its last lines
//! name them.

use super::waits::Waits;
use crate::archive::counted;
use crate::question::ending::{self, Screen};

/// The units of a question, each once for its set of repositories.
#[derive(Default)]
pub(super) struct Units {
    /// Those that would run outside the sandbox.
    outside: Vec<String>,
    /// The others.
    inside: Vec<String>,
}

impl Units {
    /// Returns these units with those of `waits` that ask for a permission or
    /// a secret, each with `of` after its name.
    pub(super) fn with(mut self, waits: &Waits, of: &str) -> Self {
        let growth = waits.growth().into_iter().flat_map(|growth| growth.apps());
        let mut units: Vec<String> = growth.map(|(app, _)| app.to_string()).collect();
        for asked in waits.secrets() {
            if !units.contains(&asked.unit) {
                units.push(asked.unit.clone());
            }
        }
        for unit in units {
            let secrets = waits.secrets().filter(|asked| asked.unit == unit).count();
            let reads = match secrets {
                0 => String::new(),
                count => format!(", reads {}", counted(count, "secret", "secrets")),
            };
            if waits.runs_outside(&unit) {
                self.outside
                    .push(format!("{unit}{of}, outside the sandbox{reads}"));
            } else {
                self.inside
                    .push(format!("{unit}{of}, in the sandbox{reads}"));
            }
        }
        self
    }

    /// Returns the ending at `screen` of the question that asks with `asks`
    /// and lists `secrets` secrets: the units outside the sandbox before the
    /// others, their number and that of the secrets. It is `asks` alone when no
    /// unit would run outside the sandbox and none asks for a secret.
    pub(super) fn ending(self, screen: Screen, secrets: usize, asks: &str) -> String {
        let outside = self.outside.len();
        let mut entries = self.outside;
        entries.extend(self.inside);
        let total = entries.len();
        let out = format!(
            "{outside} of {} would run outside the sandbox",
            counted(total, "unit", "units")
        );
        let read = format!(
            "yes lets mxv read {}",
            counted(secrets, "secret", "secrets")
        );
        let numbers = match (outside, secrets) {
            (0, 0) => return asks.to_owned(),
            (_, 0) => format!("{out}."),
            (0, _) => format!("A {read}."),
            (_, _) => format!("{out}, and a {read}."),
        };
        let rest = |left: usize| {
            let named = total.saturating_sub(left);
            match outside.saturating_sub(named) {
                _ if outside == 0 => format!("and {left} more, which the list above names"),
                more => format!(
                    "and {left} more, {more} of them outside the sandbox, which the list above names"
                ),
            }
        };
        ending::ending(screen, &entries, rest, &format!("{numbers}\n{asks}"))
    }
}
