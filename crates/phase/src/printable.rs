//! The form in which phase and its host program show text that they did not
//! choose, such as a folder's name, an error, or the name of an object that an
//! app made. The rules stand here once, and `multiverse` exports them too.

use std::cmp::Ordering;
use std::fmt;

/// Returns `text`, a sentence, with each character that no terminal shows
/// written as its Unicode escape, such as `\u{1b}`: each control and format
/// character, each other character that Unicode calls default-ignorable, such
/// as a variation selector, the braille blank U+2800, and each line or
/// paragraph separator.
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

/// Returns `text` in quotation marks, as a sentence shows a name, a path or
/// another value that a repository, a build, a file or another program chose.
/// Each character that [`printable`] escapes is escaped, and so is each
/// quotation mark, backslash, backtick and `$`, each space that follows a
/// space, and each blank that is no ASCII space.
///
/// ```
/// assert_eq!(phase::in_quotes("dist/a b"), "\"dist/a b\"");
/// assert_eq!(
///     phase::in_quotes("a\"b`c`,  $d"),
///     "\"a\\\"b\\u{60}c\\u{60}, \\u{20}\\u{24}d\""
/// );
/// ```
#[must_use]
pub fn in_quotes(text: &(impl fmt::Display + ?Sized)) -> String {
    let text = text.to_string();
    let mut shown = String::with_capacity(text.len() + 2);
    shown.push('"');
    let mut after_space = false;
    for character in text.chars() {
        match character {
            '"' => shown.push_str("\\\""),
            '\\' => shown.push_str("\\\\"),
            ' ' if !after_space => shown.push(' '),
            '`' | '$' => shown.extend(character.escape_unicode()),
            _ if character.is_whitespace() || escaped(character) => {
                shown.extend(character.escape_unicode());
            }
            _ => shown.push(character),
        }
        after_space = character == ' ';
    }
    shown.push('"');
    shown
}

/// Returns each of `texts` as [`in_quotes`] shows it, joined by `separator`.
#[must_use]
pub fn each_in_quotes<T: fmt::Display>(
    texts: impl IntoIterator<Item = T>,
    separator: &str,
) -> String {
    let texts: Vec<String> = texts.into_iter().map(|text| in_quotes(&text)).collect();
    texts.join(separator)
}

/// Reports whether [`printable`] replaces `character` with its escape.
fn escaped(character: char) -> bool {
    character.is_control() || is_hidden(character)
}

/// Reports whether a terminal shows nothing for `character`, which is no
/// control character.
fn is_hidden(character: char) -> bool {
    let point = u32::from(character);
    HIDDEN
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

/// The code-point ranges of the characters that a terminal shows nothing for,
/// sorted, with the first and last code point of each range: general category Cf
/// and the property Default_Ignorable_Code_Point in Unicode 16.0, the line and
/// paragraph separators, and the braille blank U+2800.
///
/// RUST-10: the standard library has no test for them, and a crate of Unicode
/// tables would be a dependency for 26 ranges. This table is updated by hand from
/// `UnicodeData.txt` and `DerivedCoreProperties.txt` when a new Unicode version
/// adds a format character. The default-ignorable ranges hold the code points
/// that Unicode has reserved for later ones.
const HIDDEN: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x2028, 0x202E),
    (0x2060, 0x206F),
    (0x2800, 0x2800),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

#[cfg(test)]
mod tests;
