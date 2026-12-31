//! Hides the secret values that mxv knows in text that it did not write, such as
//! the lines of a unit's log that a failed start quotes.
//!
//! mxv knows a value when it gave the value to a unit itself: a value that a
//! starmap file declares as a secret or generated, and a password of a service.
//! It finds such a value where the text holds it unchanged, whatever stands
//! around it. A value of several lines, such as a private key, is also found
//! line by line, and the start of a value is found where the end of the text
//! cuts it off.
//!
//! mxv leaves out a login that it does not know in two forms, as
//! [`redacted`] says: the one before the `@` of a `scheme://` URL's host, and
//! `user:password@host` without a scheme. A login that holds a `/`, a
//! quotation mark or white space stays, and so does a password in the query
//! of a URL.
//!
//! mxv finds no secret that it does not know, such as one that a unit reads from
//! a file or receives from a server or that a manifest holds in plain text. It
//! finds no part of a value it knows, and no other form of it, such as one in
//! base64.

use crate::mirror::redacted;
use crate::redacted::{ExposeSecret as _, Redacted};

#[cfg(test)]
mod tests;

/// What stands in a text in place of a secret value.
const MASK: &str = "<secret>";

/// The fewest bytes of a part of a value that is hidden by itself: a line of a
/// value of several lines, or the start of a value that the end of the text
/// cuts off. A shorter one, such as a brace of a JSON key file, is too common
/// in other text.
const LEAST_PART: usize = 8;

/// The secret values that mxv hides in a text.
#[derive(Debug)]
pub(crate) struct Masks(Vec<Redacted>);

impl Masks {
    /// Returns the masks of `values`. White space around a value and around
    /// each of its lines does not count, and an empty value hides nothing.
    pub(crate) fn of(values: impl IntoIterator<Item = Redacted>) -> Self {
        let mut hidden = Vec::new();
        for value in values {
            let whole = value.expose_secret().trim();
            if whole.contains('\n') {
                hidden.extend(
                    whole
                        .lines()
                        .map(str::trim)
                        .filter(|line| line.len() >= LEAST_PART)
                        .map(|line| Redacted::new(line.to_owned())),
                );
            }
            if !whole.is_empty() {
                hidden.push(Redacted::new(whole.to_owned()));
            }
        }
        Self(hidden)
    }

    /// Returns `text` with [`MASK`] in place of each secret value, and without
    /// the user name and password of each URL. Values that overlap or touch
    /// share one mask. When `text` does not end with a line break, as when a
    /// process is stopped in the middle of a write, the start of a value of at
    /// least [`LEAST_PART`] bytes that ends it is hidden too.
    pub(crate) fn hide(&self, text: &str) -> String {
        let mut hidden = vec![false; text.len()];
        if !text.ends_with('\n') {
            let cut = self.0.iter().map(|value| cut_off(value, text)).max();
            let from = text.len() - cut.unwrap_or_default();
            hidden.iter_mut().skip(from).for_each(|byte| *byte = true);
        }
        for value in &self.0 {
            let value = value.expose_secret();
            for (at, _) in text.char_indices() {
                if text.get(at..).is_some_and(|rest| rest.starts_with(value))
                    && let Some(covered) = hidden.get_mut(at..at + value.len())
                {
                    covered.fill(true);
                }
            }
        }
        let mut shown = String::with_capacity(text.len());
        let mut masked = false;
        for (at, character) in text.char_indices() {
            let covered = hidden.get(at) == Some(&true);
            if !covered {
                shown.push(character);
            } else if !masked {
                shown.push_str(MASK);
            }
            masked = covered;
        }
        redacted(&shown)
    }
}

/// Returns how many bytes the longest start of `value` has that ends `text`, or
/// 0 when it has fewer than [`LEAST_PART`].
fn cut_off(value: &Redacted, text: &str) -> usize {
    let value = value.expose_secret();
    value
        .char_indices()
        .map(|(end, _)| end)
        .rev()
        .take_while(|end| *end >= LEAST_PART)
        .find(|end| value.get(..*end).is_some_and(|start| text.ends_with(start)))
        .unwrap_or_default()
}
