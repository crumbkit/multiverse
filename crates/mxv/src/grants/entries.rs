//! The lines that the list and the questions print for what each set of
//! repositories waits for.

use multiverse::phase::GrantPlace;
use multiverse::{AskedSecret, in_quotes, printable};

use super::waits::Waits;
use crate::archive::counted;
use crate::failures::shown;

/// The lines of several sets of repositories.
#[derive(Debug, Default)]
pub(super) struct Entries {
    /// The lines of each set, in order, each indented by two spaces at least.
    pub(super) lines: Vec<Vec<String>>,
    /// The number of secrets that have a line of their own.
    pub(super) secrets: usize,
}

impl Entries {
    /// Returns the lines of `waits`: for each set of repositories what each
    /// unit asks for beyond its permission grant, and then each secret in the
    /// units' start order. A secret that an earlier set has too stands there
    /// alone, and the later set gives the number of them.
    pub(super) fn of(waits: &[Waits]) -> Self {
        let mut entries = Self::default();
        // Each secret with a line, and the name of the set that has it.
        let mut listed: Vec<(&AskedSecret, &str)> = Vec::new();
        for waits in waits {
            let growth = waits.growth().map(multiverse::phase::Growth::lines);
            let growth = growth.unwrap_or_default();
            let mut lines: Vec<String> = growth.iter().map(|line| printable(line)).collect();
            let mut above: Vec<(&str, usize)> = Vec::new();
            let mut added = Vec::new();
            for asked in waits.secrets() {
                let before = listed.iter().find(|(secret, _)| shared(secret, asked));
                let Some((_, name)) = before else {
                    lines.push(line(asked));
                    added.push((asked, waits.repository()));
                    continue;
                };
                match above.iter_mut().find(|(set, _)| set == name) {
                    Some((_, count)) => *count = count.saturating_add(1),
                    None => above.push((name, 1)),
                }
            }
            for (name, count) in above {
                lines.push(format!(
                    "  and the {} listed above for {}",
                    counted(count, "secret", "secrets"),
                    in_quotes(name)
                ));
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
/// into the same variable. Units of two workspace manifests, and units whose
/// checkout is not known, are different ones.
fn shared(listed: &AskedSecret, asked: &AskedSecret) -> bool {
    matches!(asked.from, Some(GrantPlace::Checkout(_))) && listed.same_read(asked)
}

/// Returns the line of `asked`, which names no value: its unit, its variable,
/// where the value comes from and the file that says so. The unit and the
/// variable are validated names.
fn line(asked: &AskedSecret) -> String {
    let without = if asked.required {
        ""
    } else {
        "; it starts without it"
    };
    format!(
        "  {} reads {} from {}, as {} says{without}",
        asked.unit,
        asked.variable,
        printable(&asked.source.granted_words()),
        in_quotes(&shown(&asked.file))
    )
}
