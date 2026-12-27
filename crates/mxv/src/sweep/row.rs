//! The rows of a sweep, its summary and the next steps of its rows.

use crumbkit::{Call, Recovery, Row};
use multiverse::{Workspace, in_quotes, update_board_mount};
use schemars::JsonSchema;
use serde::Serialize;

use super::retry;
use crate::calls;
use crate::next::Next;
use crate::units::Size;

/// What `mxv sweep` does with one workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SweepState {
    /// The run archived the workspace.
    Archived,
    /// A dry run would archive the workspace.
    WouldArchive,
    /// An earlier run had archived the workspace already, so this run
    /// changed nothing and freed nothing.
    AlreadyArchived,
    /// The run keeps the workspace, for the reason that the row gives.
    Kept,
}

/// One workspace, as `mxv sweep` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct SweepRow {
    /// The workspace's name.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    pub(crate) name: String,
    /// `archived` when the run archived the workspace, `would_archive` on
    /// a dry run, `already_archived` when an earlier run had archived it,
    /// or `kept`.
    #[row(column)]
    pub(crate) state: SweepState,
    /// The bytes that the workspace's directory took before the archive
    /// deleted it, or take on a dry run, and 0 for a workspace that the run
    /// kept or that an earlier run had archived. The archive keeps the
    /// ignored files of its checkouts in a tar outside the directory, so
    /// the disk frees a little less.
    #[row(column)]
    pub(crate) freed: Size,
    /// Why the run kept the workspace, or what failed after the archive
    /// deleted the workspace's directory, or null.
    #[row(column)]
    pub(crate) reason: Option<String>,
    /// The folder of each checkout whose uncommitted work the archive kept
    /// as work-in-progress commits. `mxv restore` puts the work back
    /// uncommitted.
    #[row(long)]
    pub(crate) uncommitted: Vec<String>,
    /// What the archive could not read or finish, one sentence for each.
    #[row(long)]
    pub(crate) warnings: Vec<String>,
    /// Each board mount whose update the run ran, such as
    /// `/repos/multiverse in /Users/you/board`.
    #[row(long)]
    pub(crate) board_mounts: Vec<String>,
    /// Each board mount update that failed, with the command that runs it
    /// again.
    #[row(long)]
    pub(crate) mount_failures: Vec<String>,
}

impl SweepRow {
    /// Returns the row of `workspace` in `state`, whose directory took
    /// `bytes`, with no reason, warning or board mount.
    pub(super) fn new(workspace: &Workspace, state: SweepState, bytes: u64) -> Self {
        Self {
            name: workspace.name.to_string(),
            state,
            freed: Size(bytes),
            reason: None,
            uncommitted: Vec::new(),
            warnings: Vec::new(),
            board_mounts: Vec::new(),
            mount_failures: Vec::new(),
        }
    }

    /// Returns the row of a workspace that the run keeps.
    pub(super) fn kept(workspace: &Workspace, reason: String) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(workspace, SweepState::Kept, 0)
        }
    }

    /// Runs the update of each board mount of `workspace`, records each
    /// update in the row, and warns about each update that failed.
    pub(super) fn update_board_mounts(&mut self, workspace: &Workspace) {
        for mount in &workspace.board_mounts {
            let text = format!(
                "{} in {}",
                in_quotes(&mount.path),
                in_quotes(&mount.board.display())
            );
            match update_board_mount(mount) {
                Ok(()) => self.board_mounts.push(text),
                Err(why) => self
                    .mount_failures
                    .push(format!("{text}: {why}; run {} to retry", retry(mount))),
            }
        }
        crate::warn(&self.mount_failures);
    }
}

/// The note that `mxv sweep` prints after its rows, and that `mxv new`
/// prints after its sweep. A dry run of `mxv new` prints
/// [`planned_before_new`].
pub(crate) struct Summary {
    /// The workspaces that the run archived, or would archive.
    pub(super) archived: usize,
    /// The bytes that they took.
    pub(super) freed: u64,
    /// Whether the run is a dry run.
    pub(super) planned: bool,
    /// The name and bytes of each workspace that the run archived whole,
    /// which the note names. A dry run
    /// and an archive that failed after it deleted the directory add none.
    pub(super) restorable: Vec<(String, u64)>,
}

impl Summary {
    /// Returns the note's lines: one for each workspace in `restorable`,
    /// then the total. Each line names the command that brings the workspace
    /// back.
    pub(super) fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .restorable
            .iter()
            .map(|(name, bytes)| {
                format!(
                    "mxv archived the workspace {name} and freed {}; {} brings it back.",
                    Size(*bytes),
                    calls::ticked(&calls::restore(name))
                )
            })
            .collect();
        lines.push(self.total());
        lines
    }

    /// Returns the sentence that counts the workspaces and the bytes.
    fn total(&self) -> String {
        let (verb, noun) = if self.planned {
            ("would archive", "would free")
        } else {
            ("archived", "freed")
        };
        format!(
            "mxv {verb} {} and {noun} {}.",
            counted(self.archived),
            Size(self.freed)
        )
    }
}

/// Returns the words for `count` workspaces, such as `2 workspaces`.
fn counted(count: usize) -> String {
    if count == 1 {
        "1 workspace".to_owned()
    } else {
        format!("{count} workspaces")
    }
}

/// Returns the lines that a dry run of `mxv new` prints about the sweep that
/// the run starts with: one for each workspace of `rows` that it would
/// archive, the total of `summary`, how many workspaces the dry run left
/// `unchecked` because its time ran out, and the flag that leaves them all
/// alone. It returns no line when the sweep would archive nothing and
/// checked every workspace.
pub(super) fn planned_before_new(
    rows: &[SweepRow],
    summary: &Summary,
    unchecked: usize,
) -> Vec<String> {
    let mut lines: Vec<String> = rows
        .iter()
        .filter(|row| row.state == SweepState::WouldArchive)
        .map(|row| {
            format!(
                "mxv would first archive the merged workspace {}, which frees {} and deletes its docker volumes with the data in them.",
                row.name, row.freed
            )
        })
        .collect();
    let told = lines.len() + unchecked;
    if !lines.is_empty() {
        lines.push(summary.total());
    }
    if unchecked > 0 {
        let those = if unchecked == 1 { "it" } else { "those" };
        lines.push(format!(
            "mxv ran out of time to check {}, and the run without --dry-run may archive {those} too.",
            counted(unchecked)
        ));
    }
    if told > 0 {
        let them = if told == 1 {
            "it as it is"
        } else {
            "them as they are"
        };
        lines.push(format!("With --no-sweep, mxv new leaves {them}."));
    }
    lines
}

/// The most rows of a sweep that have a next step each.
pub(super) const MOST_STEPS: usize = 10;

/// Returns the next steps of a sweep that printed `rows`: the command that
/// finishes each archive that failed after it deleted the directory, at most
/// [`MOST_STEPS`], and the list of the archives when more failed. A workspace
/// that is archived needs nothing more, so it has no step: an agent takes each
/// step, and a restore would undo the sweep. The note names the restore.
pub(super) fn steps(rows: &[SweepRow]) -> Vec<Next> {
    let all: Vec<Next> = rows
        .iter()
        .filter(|row| row.state == SweepState::Archived && row.reason.is_some())
        .map(|row| {
            let about = format!(
                "The archive of {} deleted the workspace's directory and then failed, and the command finishes it",
                row.name
            );
            Next::new(about, Recovery::Run(calls::archive(&row.name)))
        })
        .collect();
    let more = all.len() > MOST_STEPS;
    let list = Next::new(
        "List every archive, those of this sweep that have no step here included",
        Recovery::Run(Call::new(&["list"]).flag("archived").flag("all")),
    );
    all.into_iter()
        .take(MOST_STEPS)
        .chain(more.then_some(list))
        .collect()
}
