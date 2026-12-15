//! The form in which mxv shows text that it did not choose, such as a
//! folder's name, an error, or the name of an object that a unit made.

/// Returns `text` with each control character, and each character that
/// reorders text in a terminal, written as its Unicode escape, such as
/// `\u{1b}`, so a folder name, an error or an object's name that holds an
/// escape sequence cannot hide or rewrite the lines that mxv prints.
#[must_use]
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control()
            || matches!(
                character,
                '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            shown.extend(character.escape_unicode());
        } else {
            shown.push(character);
        }
    }
    shown
}
