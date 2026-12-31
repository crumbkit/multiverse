//! How the text of a listing prints a name or a path.

use multiverse::in_quotes;

/// Returns `text` as a sentence prints it: bare, or in quotation marks when a
/// character of it needs an escape, such as a line break, which would
/// otherwise start a line of its own.
pub(crate) fn bare_or_quoted(text: &str) -> String {
    let quoted = in_quotes(&text);
    if quoted == ["\"", text, "\""].concat() {
        text.to_owned()
    } else {
        quoted
    }
}
