//! The command lines that mxv prints in its hints, results and warnings,
//! such as `git -C <checkout> stash pop`.
//!
//! A value in such a line, such as a file name, a branch or an origin, can
//! hold a space or a quote. [`line`] quotes each word with crumbkit's
//! `quote`, so sh, bash, zsh and fish each read it back as one word when a
//! person pastes the line.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crumbkit::help::quote;

#[cfg(test)]
mod places_tests;
#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;

/// One word of a command line: a text, or a path that is UTF-8.
pub(crate) trait Word {
    /// Returns the word's text, or `None` for a path that is not UTF-8,
    /// which no quoting can print as a person would type it.
    fn text(&self) -> Option<&str>;
}

impl Word for &str {
    fn text(&self) -> Option<&str> {
        Some(self)
    }
}

impl Word for String {
    fn text(&self) -> Option<&str> {
        Some(self)
    }
}

impl Word for Cow<'_, str> {
    fn text(&self) -> Option<&str> {
        Some(self)
    }
}

impl Word for &Path {
    fn text(&self) -> Option<&str> {
        self.to_str()
    }
}

impl Word for PathBuf {
    fn text(&self) -> Option<&str> {
        self.to_str()
    }
}

/// Returns `program` and `words` as one command line, with each word as
/// crumbkit's `quote` writes it, such as `git -C '/w/Jane'\''s notes' stash
/// pop`. It returns `None` when a word holds a character that
/// `crumbkit::escaped` escapes, such as a line feed, or is a path that is
/// not UTF-8, because no quoting prints such a word as a person types it.
/// It also returns `None` when a word holds a backtick. The text that holds
/// the line then names the command without it.
pub(crate) fn line(program: &str, words: &[&dyn Word]) -> Option<String> {
    let mut printed = program.to_owned();
    for word in words {
        printed.push(' ');
        printed.push_str(&quoted(word.text()?)?);
    }
    Some(printed)
}

/// Returns `text` as crumbkit's `quote` writes it, or `None` when it holds a
/// character that `crumbkit::escaped` escapes or a backtick, as [`line`]
/// does for each word.
fn quoted(text: &str) -> Option<String> {
    (crumbkit::escaped(text) == text && !text.contains('`')).then(|| quote(text))
}

/// Returns `line` between backticks, as a hint shows a command, or
/// `instead`, the words that name the command without its values, when
/// there is no line.
pub(crate) fn pasted(line: Option<String>, instead: &str) -> String {
    line.map_or_else(|| instead.to_owned(), |line| format!("`{line}`"))
}

/// Returns `text` as a sentence names a value whose command line it left
/// out: each character that `multiverse::printable` escapes, and each
/// backtick, written as its escape, such as `\u{60}`.
pub(crate) fn named(text: &str) -> String {
    multiverse::printable(text).replace('`', "\\u{60}")
}

/// Returns `git -C <dir>` with `words` and then `placeholder`, such as
/// `<BRANCH>`, as a hint shows it between backticks. When `dir` or a word
/// cannot print, it returns `git <what> in <dir>`, with `dir` as [`named`]
/// writes it.
pub(crate) fn git_in(dir: &Path, words: &[&dyn Word], placeholder: &str, what: &str) -> String {
    let mut all: Vec<&dyn Word> = vec![&"-C", &dir];
    all.extend(words);
    match line("git", &all) {
        Some(line) if placeholder.is_empty() => format!("`{line}`"),
        Some(line) => format!("`{line} {placeholder}`"),
        None => format!("git {what} in {}", named(&dir.display().to_string())),
    }
}
