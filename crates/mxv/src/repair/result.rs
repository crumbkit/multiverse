//! What `mxv repair` did with the records of one name, or with what no record
//! names, and the text that says so.

use std::fmt;

use crumbkit::Call;
use multiverse::health::Repair;
use multiverse::{WorkspaceName, in_quotes, printable};
use schemars::JsonSchema;
use serde::Serialize;

use super::orphans::OrphanRow;
use crate::caller::orphans_goes;
use crate::calls;
use crate::failures::RemoveFlags;
use crate::rows::repair_text;

/// What the repair did with the records of the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepairState {
    /// Nothing of the name is broken, or what is broken is another
    /// command's to repair, which `repair` names. With `--orphans`, the
    /// sweep deleted nothing.
    Unchanged,
    /// The directory of an archive whose pins are gone moved aside.
    MovedAside,
    /// A dry run: the directory would move aside.
    WouldMoveAside,
    /// An older archive beside a newer workspace was finished under the
    /// dated name in `archive`.
    Finished,
    /// A dry run: the older archive would be finished under that name.
    WouldFinish,
    /// The archive that a restore had already rebuilt was deleted, with its
    /// pins.
    Deleted,
    /// A dry run: the archive would be deleted.
    WouldDelete,
    /// What a restore that stopped had made was deleted, and the archive
    /// stays whole.
    Undone,
    /// A dry run: what the stopped restore made would be deleted.
    WouldUndo,
    /// An archive that stopped before it deleted any checkout was
    /// abandoned: its record, pins and ignored-files tar were deleted, and
    /// the workspace is live again with every checkout as it was.
    Abandoned,
    /// A dry run: the archive would be abandoned.
    WouldAbandon,
    /// With `--orphans`, the sweep deleted at least one item.
    Swept,
    /// With `--orphans`, a dry run: the sweep would delete at least one
    /// item.
    WouldSweep,
}

/// What `mxv repair` did, or would do on a dry run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RepairResult {
    /// The name whose records the command repaired, or null with
    /// `--orphans`.
    pub(super) name: Option<String>,
    /// What the repair did, or would do.
    pub(super) state: RepairState,
    /// The name that the older archive had, such as `docs`, or null when
    /// no archive was renamed. It differs from `name` when `name` is the
    /// dated name of a rename that an earlier repair started.
    pub(super) older: Option<String>,
    /// The dated name that the older archive takes, such as
    /// `docs-2026-11-02`, or null when no archive was renamed.
    pub(super) archive: Option<String>,
    /// The paths that hold what moved aside: the archive's directory, and
    /// its private tar of ignored files when it has one. Empty when nothing
    /// moved aside.
    pub(super) kept: Vec<String>,
    /// The command that repairs what is broken when `mxv repair` does not,
    /// such as `mxv archive --workspace docs`, or null.
    pub(super) repair: Option<String>,
    /// The repair of `repair`, for the text.
    #[serde(skip)]
    pub(super) other: Option<Repair>,
    /// The workspace's directory that undoing a stopped restore deleted, or
    /// would delete, or null when it deletes no directory.
    pub(super) directory: Option<String>,
    /// The head pin of each checkout of the archive that the deletion or
    /// the abandon deleted, or would delete, such as
    /// `refs/mxv/archives/<id>/app/head`. Each also deletes the archive's
    /// other pins, of its uncommitted work, stashes, branches and tags,
    /// which this list leaves out. An abandon names a checkout's head pin
    /// even when the archive stopped before it wrote that pin.
    pub(super) pins: Vec<String>,
    /// With `--orphans`, one row for each item that no record names. Empty
    /// without `--orphans`.
    pub(super) orphans: Vec<OrphanRow>,
    /// What the repair could not finish, one sentence for each, such as a
    /// pin that it could not delete.
    pub(super) warnings: Vec<String>,
}

impl RepairResult {
    /// Returns the result for `name` in `state`, with no other field set.
    pub(super) fn new(name: &WorkspaceName, state: RepairState) -> Self {
        Self {
            name: Some(name.to_string()),
            state,
            ..Self::sweep()
        }
    }

    /// Returns the result of `--orphans` that deleted nothing, with no
    /// row.
    pub(super) const fn sweep() -> Self {
        Self {
            name: None,
            state: RepairState::Unchanged,
            older: None,
            archive: None,
            kept: Vec::new(),
            repair: None,
            other: None,
            directory: None,
            pins: Vec::new(),
            orphans: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

impl fmt::Display for RepairResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for warning in &self.warnings {
            writeln!(formatter, "Warning: {}.", printable(warning))?;
        }
        let name = printable(self.name.as_deref().unwrap_or_default());
        let name = name.as_str();
        match self.state {
            RepairState::Unchanged if self.name.is_some() => match &self.other {
                Some(repair) => write!(
                    formatter,
                    "mxv repair changed nothing, because another command repairs the records of {name}. {}.",
                    another(repair)
                ),
                None => write!(
                    formatter,
                    "Nothing of {name} is broken, so mxv changed nothing."
                ),
            },
            // A sweep of `--orphans`, which names no workspace.
            RepairState::Unchanged | RepairState::Swept | RepairState::WouldSweep => {
                if self.orphans.is_empty() {
                    return write!(
                        formatter,
                        "mxv found nothing that no record names, so it changed nothing."
                    );
                }
                let lines: Vec<String> = self.orphans.iter().map(ToString::to_string).collect();
                write!(formatter, "{}", lines.join("\n"))
            }
            RepairState::MovedAside | RepairState::WouldMoveAside => {
                let moved = if self.state == RepairState::MovedAside {
                    "moved"
                } else {
                    "would move"
                };
                let kept = in_quotes(self.kept.first().map_or("", String::as_str));
                writeln!(
                    formatter,
                    "mxv {moved} the archive of {name} aside to {kept}, because its pins are gone and no restore could bring the workspace back."
                )?;
                if let Some(tar) = self.kept.get(1).map(in_quotes) {
                    writeln!(formatter, "Its ignored files stay in {tar}.")?;
                }
                write!(formatter, "Nothing is deleted. {}.", aside_deletion())
            }
            RepairState::Finished | RepairState::WouldFinish => {
                let dated = printable(self.archive.as_deref().unwrap_or_default());
                let name = self
                    .older
                    .as_deref()
                    .map_or_else(|| name.to_owned(), printable);
                if self.state == RepairState::Finished {
                    write!(
                        formatter,
                        "mxv finished the older archive of {name} as {dated}. {} brings it back.",
                        calls::ticked(&calls::restore(&dated))
                    )
                } else {
                    write!(
                        formatter,
                        "mxv would finish the older archive of {name} as {dated}."
                    )
                }
            }
            RepairState::Deleted => write!(
                formatter,
                "mxv deleted the archive of {name}, which the restore had already rebuilt."
            ),
            RepairState::WouldDelete => write!(
                formatter,
                "mxv would delete the archive of {name}, which the restore had already rebuilt."
            ),
            RepairState::Undone | RepairState::WouldUndo => {
                let made = self.directory.as_deref().map_or_else(
                    || "what the restore had made".to_owned(),
                    |directory| {
                        format!(
                            "what the restore had made, such as {}",
                            in_quotes(&directory)
                        )
                    },
                );
                let (undid, deleted, brings) = if self.state == RepairState::Undone {
                    ("undid", "deleted", "brings")
                } else {
                    ("would undo", "would delete", "then brings")
                };
                write!(
                    formatter,
                    "mxv {undid} the restore of {name} that stopped: it {deleted} {made}. The archive stays whole, and {} {brings} the workspace back.",
                    calls::ticked(&calls::restore(name))
                )
            }
            RepairState::Abandoned => write!(
                formatter,
                "mxv abandoned the archive of {name}, which stopped before it deleted any checkout: it deleted the archive's record, pins and ignored-files tar, and the workspace {name} is live again."
            ),
            RepairState::WouldAbandon => write!(
                formatter,
                "mxv would abandon the archive of {name}, which stopped before it deleted any checkout: it would delete the archive's record, pins and ignored-files tar, and the workspace {name} would be live again."
            ),
        }
    }
}

/// Returns the sentence that names `repair`, which `mxv repair` leaves to
/// another command. A removal deletes the workspace, so a person runs it once
/// its dry run has named what goes.
fn another(repair: &Repair) -> String {
    match repair {
        Repair::Archive(name) => format!(
            "{} finishes the archive",
            calls::ticked(&calls::archive(name.as_str()))
        ),
        Repair::Remove(name) => {
            let remove = calls::remove(name.as_str());
            format!(
                "{} names what a removal deletes; {}",
                calls::ticked(&calls::dry_run(remove.clone())),
                calls::left_to_person(&remove, &RemoveFlags::default().goes())
            )
        }
        Repair::Repair(name) => format!(
            "{} names what a repair of them does",
            calls::ticked(&calls::dry_run(calls::repair(name.as_str())))
        ),
        Repair::MoveAside(_) => repair_text(repair),
    }
}

/// Returns the sentences about the deletion of each archive that a repair
/// moved aside. The command deletes everything else that no record names too,
/// so a person runs it.
fn aside_deletion() -> String {
    let call = Call::new(&["repair"]).flag("orphans").flag("delete_aside");
    format!(
        "{} lists these paths, with everything else that no record names. Once nobody needs any of it, {}",
        calls::ticked(&calls::dry_run(call.clone())),
        calls::left_to_person(&call, &orphans_goes(true, false))
    )
}
