//! The one place where mxv puts a question to a person, and the form in
//! which a question shows text that a repository controls, such as a path
//! that its `mxv.toml` declares disposable.
//!
//! Each question passes every such text through [`printable`], which also
//! escapes a line feed, and shows a name or a path of a repository or a build
//! through [`in_quotes`], as the messages and the steps of mxv do. [`confirm`] and `ask_to` in crates/mxv/src/terminal.rs then give crumbkit
//! each line of the whole question as one item of [`Lines`], which escapes
//! it again, so a text that a question forgot to escape still cannot hide,
//! erase or reorder what the person reads. Such a text could only add a
//! line. clippy.toml refuses crumbkit's own methods everywhere else.

use std::path::Path;

use crumbkit::{Lines, Run, Yes};
use multiverse::{in_quotes, printable};

pub(crate) mod ending;
pub(crate) mod heard;
#[cfg(test)]
mod refusals_tests;
#[cfg(test)]
pub(crate) mod results_tests;
#[cfg(test)]
mod safe_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod tests;

/// A question that no flag answers, and what a person who types `d` reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    /// The question, to which crumbkit adds ` [y/N] `.
    pub(crate) text: String,
    /// Every detail and then the question again, or `None` when `d` is an answer
    /// like any other, which is a no.
    pub(crate) detailed: Option<String>,
}

impl From<&str> for Question {
    /// Returns the question `text`, which has no details.
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            detailed: None,
        }
    }
}

impl From<&Self> for Question {
    fn from(question: &Self) -> Self {
        question.clone()
    }
}

/// Asks `question` with crumbkit's `Run::confirm`, with each line of it as
/// [`lines`] returns it.
///
/// # Errors
///
/// Returns the failures of `Run::confirm`: the person did not answer yes,
/// or no person can answer and `yes` is not set.
pub(crate) fn confirm(output: &mut Run, yes: Yes, question: &str) -> Result<(), crumbkit::Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/question.rs owns the questions, and escapes this one"
    )]
    output.confirm_lines(yes, lines(question))
}

/// Returns one line of [`Lines`] for each line of `question`, each as
/// [`printable`] shows it, so only the breaks between them reach the
/// terminal as line feeds. A line feed at the end of `question` adds no line.
pub(crate) fn lines(question: &str) -> Lines {
    let question = question.strip_suffix('\n').unwrap_or(question);
    Lines::new(question.split('\n').map(printable))
}

/// Returns `path` as [`in_quotes`] shows it, for a question, or for the
/// message or the hint of a refusal. A field of a refusal keeps the raw
/// path, which `crate::failures::shown` returns.
pub(crate) fn seen(path: &Path) -> String {
    in_quotes(&path.display().to_string())
}

/// Returns `texts`, each as [`in_quotes`] shows it, joined by commas, as a
/// question lists them.
pub(crate) fn listed(texts: &[String]) -> String {
    let texts: Vec<String> = texts.iter().map(in_quotes).collect();
    texts.join(", ")
}

/// Returns the first ten of `texts` as [`listed`] shows them, and how many more
/// there are, so that a message with many stays short.
pub(crate) fn first_listed(texts: &[String]) -> String {
    const MOST: usize = 10;
    let shown = listed(texts.get(..MOST).unwrap_or(texts));
    match texts.len().saturating_sub(MOST) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// Returns `texts`, which are sentences of mxv, each as [`printable`] shows it, joined by `separator`.
pub(crate) fn joined(texts: &[String], separator: &str) -> String {
    let texts: Vec<String> = texts.iter().map(|text| printable(text)).collect();
    texts.join(separator)
}
