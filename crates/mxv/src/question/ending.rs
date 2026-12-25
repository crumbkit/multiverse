//! The last lines of a question whose yes allows or runs something that a
//! repository lists.
//!
//! The list can be longer than the terminal is high, so the question repeats
//! its entries in short after it, as many as fit, and says how many more there
//! are. The line with the number stands last, directly before the words that
//! ask.

use multiverse::in_quotes;

#[cfg(test)]
mod tests;

/// The most entries that an ending repeats all of.
const MOST_ENTRIES: usize = 10;

/// The entries that an ending repeats when there are more than
/// [`MOST_ENTRIES`].
const FEW: usize = 5;

/// The rows of the terminal that an ending leaves to what stands above it.
const SPARE_ROWS: usize = 4;

/// The most columns of a text that an ending repeats whole.
const WHOLE: usize = 70;

/// The columns of the start and of the end of a longer text that an ending
/// repeats.
const EDGE: usize = 30;

/// The size of the terminal that a person reads a question at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Screen {
    /// Its columns.
    columns: usize,
    /// Its rows.
    rows: usize,
}

#[cfg(test)]
impl Screen {
    /// The terminal that the tests of the questions ask at.
    pub(crate) const TESTED: Self = Self {
        columns: 80,
        rows: 24,
    };
}

impl Screen {
    /// Returns the screen of a terminal that says that it has `size` columns
    /// and rows. A terminal that gives no columns counts as 40 wide, and one
    /// that gives no rows as 24 high.
    pub(crate) fn of(size: Option<(u16, u16)>) -> Self {
        let (columns, rows) = size.unwrap_or_default();
        let or = |given: u16, other: usize| if given == 0 { other } else { given.into() };
        Self {
            columns: or(columns, 40),
            rows: or(rows, 24),
        }
    }

    /// Returns the rows that `text` takes at most. A character that takes two
    /// columns can leave the last column of a row empty.
    fn rows_of(self, text: &str) -> usize {
        let columns = self.columns.saturating_sub(1).max(1);
        let rows = |line: &str| width(line).div_ceil(columns).max(1);
        text.split('\n').map(rows).sum()
    }
}

/// Returns the most columns that `text` takes: two for each character outside
/// ASCII.
fn width(text: &str) -> usize {
    let columns = |character: char| if character.is_ascii() { 1 } else { 2 };
    text.chars().map(columns).sum()
}

/// Returns `text` in quotation marks, or its start and its end when it is
/// long, because the list above holds it whole.
pub(crate) fn brief(text: &str) -> String {
    let whole = in_quotes(text);
    if width(&whole) <= WHOLE {
        return whole;
    }
    let mut start = String::new();
    for character in text.chars() {
        start.push(character);
        if width(&in_quotes(&start)) > EDGE {
            start.pop();
            break;
        }
    }
    let mut end = String::new();
    for character in text.chars().rev() {
        end.insert(0, character);
        if width(&in_quotes(&end)) > EDGE {
            end.remove(0);
            break;
        }
    }
    format!(
        "{} … {} ({} characters, in full above)",
        in_quotes(&start),
        in_quotes(&end),
        text.chars().count()
    )
}

/// Returns how many of `count` entries a text repeats at most: all of them, or
/// the first few when there are more than [`MOST_ENTRIES`].
pub(crate) const fn most_of(count: usize) -> usize {
    if count > MOST_ENTRIES { FEW } else { count }
}

/// Returns the words for the `left` entries that a list of units leaves out,
/// when `outside` of all its units run outside the sandbox and the list names
/// those first, `named` entries in all.
pub(crate) fn and_more(left: usize, outside: usize, named: usize) -> String {
    match outside.saturating_sub(named) {
        _ if outside == 0 => format!("and {left} more"),
        more => format!("and {left} more, {more} of them outside the sandbox"),
    }
}

/// Returns the ending of a question at `screen`: as many of `entries` as fit,
/// the words that `rest` gives for the number of the others, and `last`, which
/// holds the line with the number and the words that ask.
pub(crate) fn ending(
    screen: Screen,
    entries: &[String],
    rest: impl Fn(usize) -> String,
    last: &str,
) -> String {
    let most = most_of(entries.len());
    let fixed = format!("In short:\n{last} [y/N] ");
    let room = screen.rows.saturating_sub(SPARE_ROWS);
    for shown in (1..=most).rev() {
        let named = entries.iter().take(shown);
        let mut lines: Vec<String> = named.map(|entry| format!("  {entry}")).collect();
        if shown < entries.len() {
            lines.push(format!("  {}", rest(entries.len().saturating_sub(shown))));
        }
        let lines = lines.join("\n");
        if screen
            .rows_of(&fixed)
            .saturating_add(screen.rows_of(&lines))
            <= room
        {
            return format!("In short:\n{lines}\n{last}");
        }
    }
    last.to_owned()
}
