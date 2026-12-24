//! The checks that the texts of a plan share: a length, a first character
//! and a set of characters. Each type of text runs the checks that its rule
//! holds, in its own order, and maps a [`TextFault`] into its own error.

/// The rule that a text breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextFault {
    /// The text is empty.
    Empty,
    /// The text holds more bytes than its limit.
    TooLong,
    /// The text starts with a character other than an ASCII letter or digit.
    BadStart,
    /// The text holds this character, which it never holds.
    BadCharacter(char),
}

/// Checks that `text` holds 1 to `most` bytes.
pub(crate) const fn within(text: &str, most: usize) -> Result<(), TextFault> {
    if text.is_empty() {
        return Err(TextFault::Empty);
    }
    if text.len() > most {
        return Err(TextFault::TooLong);
    }
    Ok(())
}

/// Checks that `text` starts with an ASCII letter or digit.
pub(crate) fn starts_alphanumeric(text: &str) -> Result<(), TextFault> {
    if text.starts_with(|first: char| first.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(TextFault::BadStart)
    }
}

/// Checks that `text` holds only ASCII letters, digits and the characters
/// of `punctuation`, and names the first character that it may not hold.
pub(crate) fn only(text: &str, punctuation: &str) -> Result<(), TextFault> {
    let bad = text
        .chars()
        .find(|character| !(character.is_ascii_alphanumeric() || punctuation.contains(*character)));
    bad.map_or(Ok(()), |bad| Err(TextFault::BadCharacter(bad)))
}
