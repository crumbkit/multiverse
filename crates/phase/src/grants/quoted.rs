//! The form in which a question about a grant shows a path of a manifest.

/// Returns `path`, which a manifest wrote, in quotation marks, with a
/// backslash before each quotation mark and backslash in it and each backtick
/// as its escape. The host program escapes the control characters.
pub(super) fn quoted(path: &str) -> String {
    let mut shown = String::from("\"");
    for character in path.chars() {
        match character {
            '"' => shown.push_str("\\\""),
            '\\' => shown.push_str("\\\\"),
            '`' => shown.push_str("\\u{60}"),
            _ => shown.push(character),
        }
    }
    shown.push('"');
    shown
}
