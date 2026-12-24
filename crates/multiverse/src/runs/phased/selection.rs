//! The units that a verb hands to phase.

use phase::{AppName, Selection, Target};

use crate::phase_plan;

#[cfg(test)]
mod tests;

/// Returns the selection of the units `names`, or of every unit when
/// `names` is empty.
pub(super) fn selection(names: &[AppName]) -> Selection {
    if names.is_empty() {
        return Selection::All;
    }
    let targets = names.iter().cloned();
    Selection::only(targets.map(|app| Target { app, process: None }).collect())
}

/// Returns the app of each of `names`. It leaves none out, because
/// [`selection`] of no unit is one of every unit.
///
/// # Errors
///
/// Returns the first name that is no app's.
pub(super) fn apps<'a>(names: impl Iterator<Item = &'a String>) -> Result<Vec<AppName>, String> {
    names
        .map(|name| phase_plan::app_name(name).map_err(|_| name.clone()))
        .collect()
}
