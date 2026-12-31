//! The default text of `mxv list`, which says once what is the same for
//! every workspace. `--json`, `--fields` and `--long` print the rows as they
//! are.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crumbkit::{Document, Listing};
use multiverse::in_quotes;

use super::Listed;
use crate::next;
use crate::rows::WorkspaceRow;

#[cfg(test)]
mod tests;

/// The document of the default text, which holds the sentence above the table
/// as its summary. mxv prints it as text alone, so the JSON of `mxv list`
/// keeps the schema of [`LIST`](super::LIST).
pub(super) const SCREEN: Document<Listing<WorkspaceRow, String>> =
    Document::new("mxv", "list", 1, "One page of the workspaces, as text.")
        .when_empty("no workspace exists yet");

/// The flags that print the rows as they are.
const VIEW_FLAGS: [&str; 4] = ["--json", "--long", "--full", "--fields"];

/// The most rows that crumbkit's text prints without a flag of
/// [`PAGE_FLAGS`]. crumbkit 0.10.0 keeps its own constant private, and a test
/// compares this one with the number in the help of `--limit`.
const TEXT_ROWS: usize = 20;

/// The flags that choose how many rows print.
const PAGE_FLAGS: [&str; 2] = ["--limit", "--all"];

/// Returns the most rows that the default text prints for `args`, the whole
/// command line of a `list`, or `None` when a flag chooses what prints.
/// crumbkit reads those flags and tells a command only whether `--json` is on
/// and how many rows the page holds.
pub(crate) fn default_rows(args: &[OsString]) -> Option<usize> {
    let has = |flags: &[&str]| {
        args.iter().filter_map(|arg| arg.to_str()).any(|arg| {
            let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
            flags.contains(&flag)
        })
    };
    if has(&VIEW_FLAGS) {
        None
    } else if has(&PAGE_FLAGS) {
        Some(usize::MAX)
    } else {
        Some(TEXT_ROWS)
    }
}

/// Returns the default text of `listed`, which prints at most `most` rows: the
/// sentence that names the folder of the workspaces, the rows without what
/// the sentence or the name already says, and the steps. A page with a problem
/// gives only the steps of its problems.
pub(super) fn screen(mut listed: Listed, most: usize) -> Listing<WorkspaceRow, String> {
    let printed = listed.shown.min(most);
    let sentence = named_once(&mut listed.rows, printed);
    if listed.steps.is_empty() {
        listed.steps.extend(listed.show);
    }
    let listing = listed.page.first_of(listed.rows);
    next::with(
        listing.described("workspaces").summary(sentence),
        listed.steps,
    )
}

/// Clears each path of the first `printed` of `rows` that the returned
/// sentence gives, and each of their branches when every one has its
/// workspace's name. The table leaves out a column that is empty in every row
/// it prints.
///
/// The sentence names the folder that holds the most of the printed
/// workspaces, and the first of two that hold as many. It speaks of the
/// workspaces below when `rows` holds one that does not print, because that
/// one may be elsewhere. It is empty when no printed row has its workspace's
/// name as its directory.
fn named_once(rows: &mut [WorkspaceRow], printed: usize) -> String {
    let whole = rows.len() <= printed;
    let printed = printed.min(rows.len());
    let rows = rows.get_mut(..printed).unwrap_or_default();
    if rows
        .iter()
        .all(|row| row.branch.is_empty() || row.branch == row.name)
    {
        for row in &mut *rows {
            row.branch.clear();
        }
    }
    let folders: Vec<Option<PathBuf>> = rows.iter().map(folder).collect();
    let count = |folder: &Path| {
        folders
            .iter()
            .flatten()
            .filter(|other| *other == folder)
            .count()
    };
    // `max_by_key` returns the last of equal counts.
    let Some(common) = folders
        .iter()
        .flatten()
        .rev()
        .max_by_key(|folder| count(folder))
    else {
        return String::new();
    };
    let mut elsewhere = false;
    for (row, folder) in rows.iter_mut().zip(&folders) {
        if folder.as_ref() == Some(common) {
            row.path.clear();
        } else {
            elsewhere = true;
            if row.path.is_empty() {
                "unknown".clone_into(&mut row.path);
            }
        }
    }
    let which = match (whole, elsewhere) {
        (true, false) => "Each workspace",
        (true, true) => "Each workspace with no PATH below",
        (false, false) => "Each workspace below",
        (false, true) => "Each workspace below with no PATH",
    };
    format!("{which} is at {}.", shown_place(common))
}

/// Returns the directory of the workspace `<NAME>` in `folder`. It stands in
/// quotation marks when a character of it needs an escape, such as a line
/// break, which would otherwise start a line of its own.
fn shown_place(folder: &Path) -> String {
    let place = folder.join("<NAME>").display().to_string();
    let quoted = in_quotes(&place);
    if quoted == ["\"", &place, "\""].concat() {
        place
    } else {
        quoted
    }
}

/// Returns the folder that holds the directory of `row`, or `None` when the
/// directory does not have the workspace's name.
fn folder(row: &WorkspaceRow) -> Option<PathBuf> {
    let path = Path::new(&row.path);
    (path.file_name()? == row.name.as_str())
        .then(|| path.parent().map(Path::to_path_buf))
        .flatten()
}
