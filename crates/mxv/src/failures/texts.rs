//! The messages of two failures of mxv whose text takes more than one
//! sentence to build.

use std::fmt;
use std::path::Path;

use multiverse::printable;

use crate::question::{listed, seen};

/// Writes why the config file at `path` is invalid, at `line` when the
/// parser names one.
pub(super) fn bad_config(
    formatter: &mut fmt::Formatter<'_>,
    path: &Path,
    line: Option<usize>,
    reason: &str,
) -> fmt::Result {
    match line {
        Some(line) => write!(
            formatter,
            "the config file {} is invalid at line {line}: {}",
            seen(path),
            printable(reason)
        ),
        None => write!(
            formatter,
            "the config file {} is invalid: {}",
            seen(path),
            printable(reason)
        ),
    }
}

/// Writes the text of [`MxvFailure::Unpushed`]: the clone's unpushed
/// commits, counted against the clone's remote branches and the heads and
/// tags that the clone's mirror last fetched from origin, and when the
/// mirror did so.
pub(super) fn unpushed_text(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &Path,
    commits: u32,
    fetched_ago: Option<&crumbkit::Age>,
) -> fmt::Result {
    write!(
        formatter,
        "the clone {} of the workspace {name} holds {commits} {} that origin did not hold",
        seen(path),
        if commits == 1 { "commit" } else { "commits" }
    )?;
    match fetched_ago {
        Some(age) => write!(formatter, " when its mirror last fetched origin {age} ago"),
        None => write!(formatter, " and its mirror has never fetched origin"),
    }
}

/// Writes the text of [`MxvFailure::Stashed`](super::MxvFailure::Stashed): the
/// clone at `path` of the workspace `name` holds `stashes` stash entries.
pub(super) fn stashed_text(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &Path,
    stashes: u32,
    archives: Option<&[String]>,
) -> fmt::Result {
    write!(
        formatter,
        "the clone {} of the workspace {name} holds {stashes} stash {}{}",
        seen(path),
        if stashes == 1 { "entry" } else { "entries" },
        kept_clause(archives)
    )
}

/// Returns the end of the message of a refused removal that says where the work
/// goes when an archive is offered: the archive keeps it. `archives` holds the
/// declared browser-test output that the archive deletes, which the clause
/// names, and is `None` when no archive is offered.
pub(super) fn kept_clause(archives: Option<&[String]>) -> String {
    match archives {
        None => String::new(),
        Some([]) => {
            "; an archive of the workspace keeps all of it, and a restore brings it back".to_owned()
        }
        Some(output) => format!(
            "; an archive of the workspace keeps this work, and a restore brings it back, but the archive deletes the browser-test output {}, which the repository's mxv.toml declares disposable",
            listed(output)
        ),
    }
}
