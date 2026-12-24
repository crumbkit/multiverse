//! The last lines of a question about grants, which stand directly before
//! `Grant them?`.
//!
//! A list can be longer than a terminal is high, so the question repeats what
//! matters most after it: the units that would run outside the sandbox, or
//! each secret and the unit that reads it. A repeated name is short, and an
//! ending that would still be long gives the number and names the list.

use multiverse::{AskedSecret, SecretSource, in_quotes};

/// The most entries that an ending repeats.
const MOST_ENTRIES: usize = 10;

/// The most rows that an ending takes in a terminal of [`COLUMNS`] columns,
/// so that a terminal of 24 rows shows it whole beside the question.
const MOST_ROWS: usize = 18;

/// The columns of the narrowest terminal that the rows are counted for.
const COLUMNS: usize = 80;

/// The most characters of a name that an ending repeats whole.
const MOST_CHARACTERS: usize = 100;

/// The characters at the start and at the end of a longer name that an
/// ending repeats.
const EDGE: usize = 40;

/// Returns `name` in quotation marks, or its start and its end when it is
/// long, because the list above holds it whole.
pub(super) fn brief(name: &str) -> String {
    let count = name.chars().count();
    if count <= MOST_CHARACTERS {
        return in_quotes(name);
    }
    let start: String = name.chars().take(EDGE).collect();
    let end: String = name.chars().skip(count.saturating_sub(EDGE)).collect();
    format!(
        "{} … {} ({} characters, in full above)",
        in_quotes(&start),
        in_quotes(&end),
        count
    )
}

/// Reports whether an ending of `text` that holds `entries` stays in sight.
fn fits(entries: usize, text: &str) -> bool {
    let rows = |line: &str| line.chars().count().div_ceil(COLUMNS).max(1);
    entries <= MOST_ENTRIES && text.lines().map(rows).sum::<usize>() <= MOST_ROWS
}

/// Returns the line that says how many units would run outside the sandbox
/// and names them with `units`, or nothing when none would.
pub(super) fn unsandboxed(units: &[String]) -> String {
    let count = match units.len() {
        0 => return String::new(),
        1 => "1 unit".to_owned(),
        count => format!("{count} units"),
    };
    let text = format!(
        "{count} would run outside the sandbox: {}.\n",
        super::and_list(units)
    );
    if fits(units.len(), &text) {
        text
    } else {
        format!("{count} would run outside the sandbox. Read the list above, which names them.\n")
    }
}

/// Returns the lines that repeat what mxv would read of `secrets`, and for
/// which unit.
pub(super) fn secrets(secrets: &[AskedSecret]) -> String {
    let count = match secrets.len() {
        1 => "1 secret".to_owned(),
        count => format!("{count} secrets"),
    };
    let mut text = format!("A yes lets mxv read {count}:\n");
    for AskedSecret { unit, source, .. } in secrets {
        let read = match (source, source.reference()) {
            (SecretSource::Reference { .. }, Some(reference)) => {
                format!("{} in {}", brief(&reference), source.store())
            }
            // The words of any other source hold only narrow names.
            _ => source.granted_words(),
        };
        text.push_str(&format!("  {unit} reads {read}\n"));
    }
    if fits(secrets.len(), &text) {
        text
    } else {
        format!("A yes lets mxv read {count}. Read the list above, which names each one.\n")
    }
}
