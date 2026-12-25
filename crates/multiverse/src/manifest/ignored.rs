//! The top-level tables of a manifest that mxv ignores although their
//! names are close to one of mxv's own, such as `[need.x]`, and phase's
//! `[process.*]`, so a misspelt table never silently declares nothing.

use toml::de::{DeTable, DeValue};

use super::top_level::{OWN_KEYS, PHASE_TABLES, RENAMED_TABLES, near_miss};
use crate::name::is_quotable;

/// A top-level table of a manifest that mxv ignores although its name is
/// close to one of mxv's own, or that is phase's `[process.*]`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IgnoredTable {
    /// The line, counted from 1, of the table's name.
    pub line: usize,
    /// What mxv ignores and why, in a sentence that quotes the table's
    /// name only when it is a bare key of at most 64 bytes.
    pub message: String,
}

/// Returns each top-level table of the manifest `text` that mxv ignores
/// although its name is close to one of mxv's own, and phase's
/// `[process.*]`, in the order of the file. A text that is not valid TOML
/// has none, because the manifest refuses it first.
#[must_use]
pub fn ignored_tables(text: &str) -> Vec<IgnoredTable> {
    let Ok(table) = DeTable::parse(text) else {
        return Vec::new();
    };
    table
        .get_ref()
        .iter()
        .filter(|(_, value)| holds_tables(value.get_ref()))
        .filter_map(|(key, _)| {
            let message = message(key.get_ref())?;
            let start = key.span().start.min(text.len());
            let line = text
                .get(..start)
                .map_or(0, |before| before.matches('\n').count())
                + 1;
            Some(IgnoredTable { line, message })
        })
        .collect()
}

/// Reports whether `value` is a table or a non-empty array of tables, as
/// the top-level tables of another tool that shares the file are.
pub(super) fn holds_tables(value: &DeValue<'_>) -> bool {
    match value {
        DeValue::Table(_) => true,
        DeValue::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|item| matches!(item.get_ref(), DeValue::Table(_)))
        }
        DeValue::String(_)
        | DeValue::Integer(_)
        | DeValue::Float(_)
        | DeValue::Boolean(_)
        | DeValue::Datetime(_) => false,
    }
}

/// Returns the sentence of the top-level table `name`, which is not one of
/// mxv's own, when mxv ignores it although its name is close to one of
/// mxv's own, or when it is phase's `[process.*]`.
pub(super) fn message(name: &str) -> Option<String> {
    if OWN_KEYS.contains(&name) {
        return None;
    }
    if name == "process" {
        return Some(
            "mxv ignores the table `[process.*]`, which is phase's, and runs only the processes of `[processes.*]`".to_owned(),
        );
    }
    if PHASE_TABLES.contains(&name) || RENAMED_TABLES.contains(&name) {
        return None;
    }
    let meant = near_miss(name)?;
    // The name is close to one of mxv's own, so it is never a token, and
    // the check of its lowercase form lets `Processes` be quoted. A name
    // whose lowercase form is not quotable, such as one with a ':' or a
    // '/', is still left out, because it can be a secret written where a
    // name belongs.
    Some(if is_quotable(&name.to_ascii_lowercase()) {
        format!(
            "mxv ignores the table `[{name}]`, whose name is close to mxv's `{meant}`, and reads nothing from it"
        )
    } else {
        format!(
            "mxv ignores a table whose name is close to mxv's `{meant}`, and reads nothing from it"
        )
    })
}
