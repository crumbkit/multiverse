//! The form in which mxv shows text that it did not choose, such as a
//! folder's name, an error, or the name of an object that a unit made.

use std::cmp::Ordering;

/// Returns `text` with each control character, each format character and
/// each line or paragraph separator written as its Unicode escape, such as
/// `\u{1b}`.
#[must_use]
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if escaped(character) {
            shown.extend(character.escape_unicode());
        } else {
            shown.push(character);
        }
    }
    shown
}

/// Returns `text` in quotation marks, as a sentence of mxv shows a name, a
/// path or another value that a repository, a build or a file chose. Each
/// character that [`printable`] escapes, each backtick, each quotation mark
/// and each backslash is escaped.
///
/// ```
/// assert_eq!(multiverse::in_quotes("dist/a b"), "\"dist/a b\"");
/// assert_eq!(
///     multiverse::in_quotes("a\"b`c"),
///     "\"a\\\"b\\u{60}c\""
/// );
/// ```
#[must_use]
pub fn in_quotes(text: &str) -> String {
    let mut shown = String::with_capacity(text.len() + 2);
    shown.push('"');
    for character in text.chars() {
        match character {
            '"' => shown.push_str("\\\""),
            '\\' => shown.push_str("\\\\"),
            '`' => shown.push_str("\\u{60}"),
            _ if escaped(character) => shown.extend(character.escape_unicode()),
            _ => shown.push(character),
        }
    }
    shown.push('"');
    shown
}

/// Returns `path` as [`in_quotes`] shows it.
pub(crate) fn path_in_quotes(path: &std::path::Path) -> String {
    in_quotes(&path.display().to_string())
}

/// Reports whether [`printable`] replaces `character` with its escape.
fn escaped(character: char) -> bool {
    character.is_control() || is_format(character) || matches!(character, '\u{2028}' | '\u{2029}')
}

/// Reports whether `character` is in Unicode general category Cf, a format
/// character.
fn is_format(character: char) -> bool {
    let point = u32::from(character);
    FORMAT
        .binary_search_by(|&(first, last)| {
            if last < point {
                Ordering::Less
            } else if first > point {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

/// The code-point ranges of general category Cf in Unicode 16.0, sorted, with
/// the first and last code point of each range.
///
/// RUST-10: the standard library has no test for general category Cf, and a
/// crate of Unicode tables would be a dependency for 21 ranges. crumbkit
/// keeps the same table in its `output::table` module, which is private to
/// it. This table is updated by hand from `UnicodeData.txt` when a new
/// Unicode version adds a format character. Until then, a format character
/// added after Unicode 16.0 prints unescaped.
const FORMAT: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

#[cfg(test)]
mod tests;
