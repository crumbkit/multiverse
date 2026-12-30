//! The documents, the arguments and the shared words of `archive`, `restore`
//! and the archive form of `remove`.
//!
//! The library in [`multiverse`] decides what an archive keeps and carries
//! it out. The modules below hold what only a command can do: the
//! workspace's lock, the question, stopping the workspace's processes, the
//! check for outside processes, and the docker volumes.

use clap::Args;
use crumbkit::{Document, DryRun, Prose, Run, Yes};
use multiverse::{Archives, Host, in_quotes};

use crate::environment::Environment;
use crate::failures::MxvFailure;

mod asking;
mod delete;
mod earlier;
pub(crate) mod failure;
mod listing;
mod options;
mod outsider;
mod remove;
mod restore;
mod restore_result;
mod result;
mod run;
mod stopped;
#[cfg(test)]
pub(crate) mod tests;
mod text;
mod unasked;

pub(crate) use delete::Deletion;
pub(crate) use earlier::moved;
pub(crate) use failure::ArchiveFailure;
pub use failure::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MIRROR_MISSING,
    ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED, ARCHIVE_PINS_GONE,
    ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
    ARCHIVE_UNFINISHED, ARCHIVE_UNKEEPABLE, ARCHIVE_VOLUMES_IN_USE, ARCHIVE_WORKSPACE_REMOVED,
    RESTORE_BRANCH_MOVED, RESTORE_COMMIT_MISSING, RESTORE_HOST_HOOK_MISSING,
    RESTORE_IGNORED_DAMAGED, RESTORE_IGNORED_TAKEN, RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN,
    RESTORE_NOT_FOUND, RESTORE_ROOT_FILE_CHANGED, RESTORE_UNFINISHED,
};
pub(crate) use listing::{list, row};
pub(crate) use options::options;
pub(crate) use outsider::{outside_reason, refuse_outsider};
pub(crate) use remove::remove;
pub(crate) use restore::restore;
use restore_result::RestoreResult;
use result::ArchiveResult;
pub(crate) use run::{Ended, archive, archive_while_merged};
pub(crate) use unasked::unasked_deletes;

/// The document that `mxv archive` prints.
pub(crate) const ARCHIVE: Document<Prose<ArchiveResult>> = Document::new(
    "mxv",
    "archive",
    2,
    "What the archive kept and where each checkout's commit is pinned, or what it would do on a dry run.",
);

/// The document that `mxv restore` prints.
pub(crate) const RESTORE: Document<Prose<RestoreResult>> = Document::new(
    "mxv",
    "restore",
    1,
    "The workspace that the restore rebuilt and each port that changed, or what it would do on a dry run.",
);

/// The arguments of `mxv archive`.
#[derive(Debug, Args)]
pub(crate) struct ArchiveArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(value_name = "NAME", conflicts_with = "workspace")]
    pub(crate) name: Option<String>,

    /// The workspace, as NAME gives it
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// Lose what the archive cannot keep, such as a paused merge or a file over archive_max_file, and list it in the archive
    #[arg(long)]
    pub(crate) force: bool,

    /// Delete the workspace's docker volumes and the data in them, which the question names; without this flag the volumes stay for the restore
    #[arg(long)]
    pub(crate) delete_volumes: bool,

    /// Print what the command would do, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Archive the workspace without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,

    /// Whether `mxv sweep` or `mxv clean` archives the workspace, which
    /// asks nothing, because the sweep proved the change merged or clean asked.
    #[arg(skip)]
    pub(crate) unattended: bool,

    /// Whether the archive refuses when any unit runs, in place of
    /// stopping the units, as `mxv clean` archives an idle workspace.
    #[arg(skip)]
    pub(crate) keeps_units: bool,

    /// Whether the archive keeps browser-test output that no question names,
    /// as `mxv reclaim` does, whose run no person confirms.
    #[arg(skip)]
    pub(crate) keeps_test_output: bool,
}

impl ArchiveArgs {
    /// Returns the workspace that the caller named, as a word or with
    /// `--workspace`. clap never gives both.
    pub(crate) fn named(&self) -> Option<&String> {
        self.name.as_ref().or(self.workspace.as_ref())
    }

    /// Reports whether the caller answered the question before it was asked,
    /// with `--yes` or because a sweep or a clean archives the workspace.
    fn answered(&self) -> bool {
        self.unattended || self.yes != Yes::default()
    }

    /// Asks `question`, unless the sweep archives without asking.
    fn confirm(&self, output: &mut Run, question: &str) -> Result<(), crumbkit::Error> {
        if self.unattended {
            return Ok(());
        }
        crate::question::confirm(output, self.yes, question)
    }
}

/// The arguments of `mxv restore`.
#[derive(Debug, Args)]
pub(crate) struct RestoreArgs {
    /// The name of the archived workspace
    pub(crate) name: String,

    /// Restore without the ignored files whose copy in the archive is missing or damaged, and list them as lost
    #[arg(long)]
    pub(crate) force: bool,

    /// Fetch origin into each clone's mirror, making the mirror again when it is gone or has lost its pins, and restore only what origin holds; this is the only option that opens a network connection
    #[arg(long)]
    pub(crate) from_origin: bool,

    /// Print what the command would do, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Restore the workspace without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

/// Returns `count` with the noun that fits it, such as `1 file`.
pub(crate) fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Returns `items` joined as a sentence joins them, such as `a, b and c`.
pub(crate) fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Returns the sentence that ends the question of a command that deletes
/// the docker volumes `names`, such as ` It deletes the docker volumes "a" and
/// "b" and the data in them.`, or nothing when there is no volume. `mxv
/// remove`, `mxv remove --archived` and `mxv archive` use it.
pub(crate) fn volumes_clause(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => format!(
            " It deletes the docker volume {} and the data in it.",
            in_quotes(only)
        ),
        _ => {
            let names: Vec<String> = names.iter().map(in_quotes).collect();
            format!(
                " It deletes the docker volumes {} and the data in them.",
                and_list(&names)
            )
        }
    }
}

/// Returns the archives that `environment` names.
pub(crate) fn archives(environment: &Environment) -> Result<Archives, MxvFailure> {
    Ok(Archives::new(environment.archives()?, environment.archive_data()?).with_host(Host::mxv()))
}
