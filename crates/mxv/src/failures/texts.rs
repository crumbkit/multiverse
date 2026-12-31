//! The messages of the failures of mxv whose text takes more than one
//! sentence to build.

use std::fmt;
use std::path::Path;

use multiverse::printable;

use crate::question::{first_listed, listed, seen};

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

/// The commits of a clone, or of a worktree's submodules, that no remote branch
/// of the `origin` holds.
#[derive(Debug, Default)]
pub(crate) struct Unpushed {
    /// Whether the checkout is a worktree, whose submodules hold the commits.
    pub(crate) in_worktree: bool,
    /// The number of commits that deleting the checkout would lose.
    pub(crate) commits: u32,
    /// Each of those commits with the reference that holds it.
    pub(crate) held: Vec<String>,
    /// Each linked worktree made from the clone whose `HEAD` is one of them.
    pub(crate) worktrees: Vec<String>,
    /// Whether git cannot read a submodule of the clone, whose commits
    /// `commits` then leaves out.
    pub(crate) unread: bool,
    /// How long ago the clone's mirror last fetched from origin. The
    /// count compares against the heads and tags that the mirror held
    /// then, and against the clone's own remote branches. `None` when
    /// the mirror has never fetched.
    pub(crate) fetched_ago: Option<crumbkit::Age>,
}

/// Writes the text of [`MxvFailure::Unpushed`](super::MxvFailure::Unpushed): the
/// checkout's unpushed commits, for a clone counted against the clone's remote
/// branches and the heads and tags that the clone's mirror last fetched from
/// origin, when the mirror did so, a submodule that git cannot read, the first
/// commits with what holds each, and the linked worktrees that are at one.
pub(super) fn unpushed_text(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &Path,
    work: &Unpushed,
) -> fmt::Result {
    write!(
        formatter,
        "the {} {} of the workspace {name}",
        if work.in_worktree {
            "checkout"
        } else {
            "clone"
        },
        seen(path)
    )?;
    let commits = work.commits;
    if commits > 0 {
        write!(
            formatter,
            " holds {commits} {} that origin did not hold",
            if commits == 1 { "commit" } else { "commits" }
        )?;
        match &work.fetched_ago {
            None if work.in_worktree => formatter.write_str(" in its submodules"),
            Some(age) => write!(formatter, " when its mirror last fetched origin {age} ago"),
            None => write!(formatter, " and its mirror has never fetched origin"),
        }?;
    }
    if work.unread {
        if commits > 0 {
            formatter.write_str(", and")?;
        }
        formatter.write_str(
            " has a submodule that git cannot read, so mxv cannot tell which commits the submodule holds",
        )?;
    }
    if !work.held.is_empty() {
        write!(formatter, "; origin lacks {}", first_listed(&work.held))?;
    }
    if !work.worktrees.is_empty() {
        write!(
            formatter,
            "; such a commit is checked out in a linked worktree made from the clone: {}",
            first_listed(&work.worktrees)
        )?;
    }
    Ok(())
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
