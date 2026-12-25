//! The texts of a starmap file's problems and of a unit's ports.

use std::collections::BTreeSet;

use starmap::{SpecError, SpecProblemKind};

/// Returns `ports` as a list of names in backticks, or `none`.
pub(super) fn port_list(ports: &BTreeSet<&str>) -> String {
    if ports.is_empty() {
        return "none".to_owned();
    }
    ports
        .iter()
        .map(|port| format!("`{port}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns why the starmap file `text` does not parse, as `error` says,
/// with each problem named by its line and its kind's code. A problem that
/// starmap gives no position, which it reports at the span `0..0`, and a
/// file that is too large are named by their code alone. Each line and
/// code is named once, in the order of its first problem.
///
/// The text holds no problem's own message, because starmap quotes the
/// value that a problem is about, which may be a secret's reference.
pub(crate) fn not_parsed(text: &str, error: &SpecError) -> String {
    let mut seen = BTreeSet::new();
    let problems: Vec<String> = error
        .problems()
        .iter()
        .map(|problem| {
            let span = problem.span();
            let kind = problem.kind();
            let code = kind.code();
            if kind == SpecProblemKind::TooLarge || span == (0..0) {
                code.to_owned()
            } else {
                format!("line {} ({code})", line_of(text, span.start))
            }
        })
        .filter(|named| seen.insert(named.clone()))
        .collect();
    format!("does not parse: {}", problems.join(", "))
}

/// Returns the line, counted from 1, that holds the byte `at` of `text`.
fn line_of(text: &str, at: usize) -> usize {
    let before = text.as_bytes().get(..at).unwrap_or(text.as_bytes());
    before.iter().filter(|byte| **byte == b'\n').count() + 1
}
