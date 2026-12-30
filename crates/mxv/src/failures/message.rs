//! The sentence that each [`MxvFailure`] prints.

use std::fmt;

use multiverse::{in_quotes, printable};

use super::texts::{bad_config, kept_clause, stashed_text, unpushed_text};
use super::{MxvFailure, origin};
use crate::question::seen;

/// Returns the message of a failure of `mxv add` that leaves the workspace
/// as it was: a workspace manifest that it needs, or an unfinished
/// checkout.
fn add_message(failure: &MxvFailure) -> String {
    match failure {
        MxvFailure::ManifestNeeded {
            name,
            manifest,
            folder,
            ..
        } => format!(
            "the workspace {name} has one checkout, {}, and a workspace manifest {} whose paths are relative to that checkout, so mxv cannot tell which paths the workspace manifest of two checkouts names",
            in_quotes(folder),
            seen(manifest)
        ),
        MxvFailure::Incomplete {
            name,
            folder,
            repository,
            ..
        } => format!(
            "an earlier `mxv add` to the workspace {name} stopped before it finished the checkout {} of {}",
            in_quotes(folder),
            seen(repository)
        ),
        MxvFailure::ExistingFolderInvalid {
            name,
            folder,
            reason,
        } => format!(
            "the folder {} of the one checkout of the workspace {name} is not a folder name, so it cannot prefix that checkout's names once the workspace has two checkouts: {}; mxv cannot rename the folder, so create a workspace with every repository and a valid folder for each",
            in_quotes(folder),
            printable(reason)
        ),
        MxvFailure::ResumeBlocked { name, path, reason } => format!(
            "mxv cannot resume the unfinished checkout {} of the workspace {name}, because {}",
            seen(path),
            printable(reason)
        ),
        MxvFailure::NotFound { .. }
        | MxvFailure::Replaced { .. }
        | MxvFailure::Creating { .. }
        | MxvFailure::Exists { .. }
        | MxvFailure::BadName { .. }
        | MxvFailure::Dirty { .. }
        | MxvFailure::IgnoredFiles { .. }
        | MxvFailure::ManifestDisposable { .. }
        | MxvFailure::Changed { .. }
        | MxvFailure::RemoveInUse { .. }
        | MxvFailure::RepairChanged { .. }
        | MxvFailure::RestoreChanged { .. }
        | MxvFailure::StrayCommits { .. }
        | MxvFailure::Unpushed { .. }
        | MxvFailure::Stashed { .. }
        | MxvFailure::Locked { .. }
        | MxvFailure::DirectoryTaken { .. }
        | MxvFailure::Unowned { .. }
        | MxvFailure::BranchExists { .. }
        | MxvFailure::FolderTaken { .. }
        | MxvFailure::BadFolder { .. }
        | MxvFailure::OriginRefused { .. }
        | MxvFailure::CheckoutNotFound { .. }
        | MxvFailure::Worktrees { .. }
        | MxvFailure::NoHome
        | MxvFailure::RelativeRoot { .. }
        | MxvFailure::BadConfig { .. }
        | MxvFailure::ConfigUnreadable { .. }
        | MxvFailure::NoLimit { .. }
        | MxvFailure::PartlyCleaned { .. }
        | MxvFailure::Library(_) => String::new(),
    }
}

/// Writes the message of [`MxvFailure::Replaced`] for the workspace `name`,
/// whose name another workspace, with the stable id `id`, took.
fn replaced(formatter: &mut fmt::Formatter<'_>, name: &str, id: &str) -> fmt::Result {
    write!(
        formatter,
        "the workspace {name} was archived or removed while mxv waited for its lock, and another workspace, with the stable id {id}, took the name, so mxv changed nothing; run the command again to act on the new workspace"
    )
}

/// Writes the message of [`MxvFailure::CheckoutNotFound`] for the workspace
/// `name`, which has checkouts in the folders `checkouts` and none in the
/// folder `checkout`.
fn no_checkout(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    checkout: &str,
    checkouts: &[String],
) -> fmt::Result {
    write!(
        formatter,
        "the workspace {name} has no checkout in the folder {}",
        in_quotes(checkout)
    )?;
    if checkouts.is_empty() {
        formatter.write_str(", and it has no checkouts")
    } else {
        write!(
            formatter,
            "; its folders are {}",
            crate::question::listed(checkouts)
        )
    }
}

impl fmt::Display for MxvFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { name } => write!(formatter, "no workspace is named {name}"),
            Self::Replaced { name, id } => replaced(formatter, name, id),
            Self::Creating { name } => write!(
                formatter,
                "mxv new did not finish the workspace {name}, so its checkouts may be missing or partial"
            ),
            Self::Exists { name } => write!(formatter, "a workspace named {name} already exists"),
            Self::BadName { name, .. } => write!(formatter, "{} is not a workspace name", in_quotes(name)),
            Self::Dirty { name, changes, archives, .. } => write!(
                formatter,
                "the workspace {name} has {} uncommitted or untracked {}{}",
                changes.len(),
                if changes.len() == 1 {
                    "change"
                } else {
                    "changes"
                },
                kept_clause(archives.as_deref())
            ),
            Self::IgnoredFiles { name, paths, archives, .. } => write!(
                formatter,
                "the workspace {name} has {} ignored {} that mxv does not treat as disposable{}",
                paths.len(),
                if paths.len() == 1 { "path" } else { "paths" },
                kept_clause(archives.as_deref())
            ),
            Self::ManifestDisposable { name, paths, .. } => write!(
                formatter,
                "the removal of the workspace {name} would delete {}, which only the repository's mxv.toml declares disposable, and --yes alone does not delete such paths",
                crate::question::listed(paths)
            ),
            Self::Changed { name } => write!(
                formatter,
                "the workspace {name} changed while mxv waited for the confirmation, so the removal would lose more than mxv showed, and mxv removed nothing"
            ),
            Self::RemoveInUse { name, reason, .. } => {
                write!(formatter, "the workspace {name} is in use: {}", printable(reason))
            }
            Self::RepairChanged { name } => write!(
                formatter,
                "the records of {name} changed after mxv asked, so mxv repaired nothing"
            ),
            Self::RestoreChanged { name, .. } => write!(
                formatter,
                "the records of {name} changed after mxv asked, so mxv changed nothing"
            ),
            Self::Locked {
                name, path, reason, ..
            } => write!(
                formatter,
                "the checkout {} of the workspace {name} is locked: {}",
                seen(path),
                if reason.is_empty() { "git gives no reason".to_owned() } else { in_quotes(reason) }
            ),
            Self::StrayCommits {
                name,
                path,
                commits,
                ..
            } => write!(
                formatter,
                "the checkout {} of the workspace {name} holds {commits} {} that no branch holds",
                seen(path),
                if *commits == 1 { "commit" } else { "commits" }
            ),
            Self::Unpushed {
                name,
                path,
                commits,
                fetched_ago,
                archives,
                ..
            } => {
                unpushed_text(formatter, name, path, *commits, fetched_ago.as_ref())?;
                formatter.write_str(&kept_clause(archives.as_deref()))
            }
            Self::Stashed {
                name,
                path,
                stashes,
                archives,
                ..
            } => stashed_text(formatter, name, path, *stashes, archives.as_deref()),
            Self::DirectoryTaken { path } => {
                write!(formatter, "the directory {} already exists", seen(path))
            }
            Self::Unowned { name, path } => write!(
                formatter,
                "the checkout {} of the workspace {name} is not a checkout that git lists",
                seen(path)
            ),
            Self::BranchExists { repository, branch } => write!(
                formatter,
                "the repository {} already has a branch named {}",
                seen(repository), in_quotes(branch)
            ),
            Self::FolderTaken { repository, folder } => write!(
                formatter,
                "the checkout of {} would take the folder {}, which another checkout of the workspace or a file that mxv writes already has",
                seen(repository), in_quotes(folder)
            ),
            Self::BadFolder { folder, reason } => {
                write!(formatter, "{} is not a folder name: {}", in_quotes(folder), printable(reason))
            }
            Self::OriginRefused { refusal } => origin::fmt_refused(formatter, *refusal),
            Self::CheckoutNotFound {
                name,
                checkout,
                checkouts,
            } => no_checkout(formatter, name, checkout, checkouts),
            Self::Worktrees { name } => write!(
                formatter,
                "the workspace {name} holds git worktrees, and mxv adds checkouts only to a workspace of clones, so create one with every repository"
            ),
            Self::ManifestNeeded { .. }
            | Self::Incomplete { .. }
            | Self::ExistingFolderInvalid { .. }
            | Self::ResumeBlocked { .. } => formatter.write_str(&add_message(self)),
            Self::NoHome => formatter.write_str(
                "mxv cannot find your home directory, which holds its state, config and data directories",
            ),
            Self::RelativeRoot { value } => write!(
                formatter,
                "MXV_ROOT is the relative path {}, and mxv needs an absolute path",
                seen(value)
            ),
            Self::BadConfig { path, line, reason, .. } => bad_config(formatter, path, *line, reason),
            Self::ConfigUnreadable { path, source } => write!(
                formatter,
                "mxv cannot read the config file {}: {source}",
                seen(path)
            ),
            Self::NoLimit { path, .. } => write!(
                formatter,
                "--over-limit needs a limit, and the config file {} sets no `max_disposable`",
                seen(path)
            ),
            Self::PartlyCleaned { name, path, .. } => write!(
                formatter,
                "mxv could not delete {} in the workspace {name}, and it deleted the workspace's other disposable paths",
                seen(path)
            ),
            Self::Library(error) => error.fmt(formatter),
        }
    }
}
