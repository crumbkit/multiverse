//! The verb `repair`, which repairs the broken records of one name that
//! `mxv list` names `mxv repair NAME` for, or with `--orphans` deletes what
//! no record names, and the document it prints.
//!
//! The library's [`Workspaces::repair`](multiverse::Workspaces::repair)
//! decides what each broken record needs and carries out the move, the
//! rename or the deletion.
//! [`Workspaces::orphans`](multiverse::Workspaces::orphans) finds what no
//! record names, and
//! [`Workspaces::sweep_orphan`](multiverse::Workspaces::sweep_orphan)
//! deletes one item. This module holds the workspace's lock and finishes a
//! renamed archive as `mxv archive -w` finishes one.

use std::fmt;

use clap::Args;
use crumbkit::{Document, DryRun, Prose, Run, Yes};
use multiverse::health::{Orphan, OrphanKind, Repaired, Swept, UNRECORDED};
use multiverse::{Lifecycle, Mode, Repairing, WorkspaceName};
use schemars::JsonSchema;
use serde::Serialize;

use crate::archive::archives;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::rows::repair_text;
use crate::units::Size;
use crate::verbs::{configured, parse_name};

/// The document that `mxv repair` prints.
pub(crate) const REPAIR: Document<Prose<RepairResult>> = Document::new(
    "mxv",
    "repair",
    1,
    "What the repair of one name's broken records, or the sweep of what no record names, did, or would do on a dry run.",
);

/// The arguments of `mxv repair`.
#[derive(Debug, Args)]
pub(crate) struct RepairArgs {
    /// The name of the workspace or archive whose records to repair
    #[arg(required_unless_present = "orphans", conflicts_with = "orphans")]
    pub(crate) name: Option<String>,

    /// List what no record names and delete its run files and run records. phase's sweep first stops the processes and removes the containers, networks and run volumes that a run record names.
    #[arg(long)]
    pub(crate) orphans: bool,

    /// With --orphans, delete the archives that a repair moved aside and the ignored files that no archive names, which hold the only copies of their files.
    #[arg(long, requires = "orphans")]
    pub(crate) delete_aside: bool,

    /// With --orphans, also delete the docker volumes that hold the data of each workspace id that no record holds.
    #[arg(long, requires = "orphans")]
    pub(crate) delete_volumes: bool,

    /// Print what the command would do, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Repair the records, or delete what --orphans lists, without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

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
    name: Option<String>,
    /// What the repair did, or would do.
    state: RepairState,
    /// The name that the older archive had, such as `docs`, or null when
    /// no archive was renamed. It differs from `name` when `name` is the
    /// dated name of a rename that an earlier repair started.
    older: Option<String>,
    /// The dated name that the older archive takes, such as
    /// `docs-2026-11-02`, or null when no archive was renamed.
    archive: Option<String>,
    /// The paths that hold what moved aside: the archive's directory, and
    /// its private tar of ignored files when it has one. Empty when nothing
    /// moved aside.
    kept: Vec<String>,
    /// The command that repairs what is broken when `mxv repair` does not,
    /// such as `mxv archive -w docs`, or null.
    repair: Option<String>,
    /// The workspace's directory that undoing a stopped restore deleted, or
    /// would delete, or null when it deletes no directory.
    directory: Option<String>,
    /// The head pin of each checkout of the archive that the deletion or
    /// the abandon deleted, or would delete, such as
    /// `refs/mxv/archives/<id>/app/head`. Each also deletes the archive's
    /// other pins, of its uncommitted work, stashes, branches and tags,
    /// which this list leaves out. An abandon names a checkout's head pin
    /// even when the archive stopped before it wrote that pin.
    pins: Vec<String>,
    /// With `--orphans`, one row for each item that no record names. Empty
    /// without `--orphans`.
    orphans: Vec<OrphanRow>,
    /// What the repair could not finish, one sentence for each, such as a
    /// pin that it could not delete.
    warnings: Vec<String>,
}

impl RepairResult {
    /// Returns the result for `name` in `state`, with no other field set.
    fn new(name: &WorkspaceName, state: RepairState) -> Self {
        Self {
            name: Some(name.to_string()),
            state,
            ..Self::sweep()
        }
    }

    /// Returns the result of `--orphans` that deleted nothing, with no
    /// row.
    const fn sweep() -> Self {
        Self {
            name: None,
            state: RepairState::Unchanged,
            older: None,
            archive: None,
            kept: Vec::new(),
            repair: None,
            directory: None,
            pins: Vec::new(),
            orphans: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// What one item that no record names is, in an [`OrphanRow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OrphanRowKind {
    /// The run files of a name that no workspace has.
    RunFiles,
    /// phase's run record and logs of a workspace id that no record holds,
    /// and with --delete-volumes its docker data volumes.
    RunRecord,
    /// The service data of a workspace id that no record holds, such as
    /// its PostgreSQL cluster and the secret that its passwords derive
    /// from.
    ServiceData,
    /// An archive that `mxv repair NAME` moved aside, with its ignored
    /// files.
    MovedAside,
    /// A directory of ignored files whose archive no record names.
    IgnoredFiles,
    /// A directory of the archives without its own record, which mxv never
    /// deletes.
    Unrecorded,
}

/// What the sweep did with one item, in an [`OrphanRow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OrphanState {
    /// The sweep deleted it.
    Deleted,
    /// A dry run: the sweep would delete it.
    WouldDelete,
    /// It stays, for the reasons that the row gives.
    Kept,
    /// The sweep began to delete it and failed, so part of it may be gone.
    /// `deleted` names the paths that are gone, and `reasons` the failure.
    PartlyDeleted,
}

/// One item that no record names, as `mxv repair --orphans` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct OrphanRow {
    /// What the item is.
    kind: OrphanRowKind,
    /// The directory, the first of a run record's paths, or the first
    /// volume's name.
    path: String,
    /// The workspace name of run files, or null.
    name: Option<String>,
    /// The workspace id of a run record or of service data, or null.
    id: Option<String>,
    /// What the sweep did with it, or would do on a dry run.
    state: OrphanState,
    /// The bytes that deleting it frees.
    size: Size,
    /// Why it stays, or why its deletion stopped, one sentence for each
    /// reason, such as that only --delete-aside deletes it. Empty when it
    /// is deleted.
    reasons: Vec<String>,
    /// The item's paths that a deletion that stopped deleted. Empty unless
    /// the state is `partly_deleted`.
    deleted: Vec<String>,
    /// The docker volumes of a run record that `--delete-volumes` lists,
    /// or those that it deleted.
    volumes: Vec<String>,
    /// Whether the item is only docker volumes, with no run record or
    /// logs, so its path is the first volume's name.
    #[serde(skip)]
    volumes_only: bool,
}

impl OrphanRow {
    /// Returns the row of `orphan` in `state`, kept for `reasons`.
    fn new(orphan: &Orphan, state: OrphanState, reasons: Vec<String>) -> Self {
        let mut volumes = Vec::new();
        let mut volumes_only = false;
        let (kind, name, id) = match &orphan.kind {
            OrphanKind::RunFiles { name } => {
                (OrphanRowKind::RunFiles, Some(name.to_string()), None)
            }
            OrphanKind::RunRecord {
                id,
                paths,
                volumes: names,
            } => {
                volumes.clone_from(names);
                volumes_only = paths.is_empty();
                (OrphanRowKind::RunRecord, None, Some(id.as_str().to_owned()))
            }
            OrphanKind::ServiceData { id } => (
                OrphanRowKind::ServiceData,
                None,
                Some(id.as_str().to_owned()),
            ),
            OrphanKind::MovedAside { .. } => (OrphanRowKind::MovedAside, None, None),
            OrphanKind::IgnoredFiles => (OrphanRowKind::IgnoredFiles, None, None),
            OrphanKind::Unrecorded => (OrphanRowKind::Unrecorded, None, None),
        };
        Self {
            kind,
            path: orphan.path.display().to_string(),
            name,
            id,
            state,
            size: Size(orphan.bytes),
            reasons,
            deleted: Vec::new(),
            volumes,
            volumes_only,
        }
    }
}

impl fmt::Display for OrphanRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = &self.path;
        let size = self.size;
        let what = match self.kind {
            OrphanRowKind::RunFiles => format!(
                "{path} ({size}), the run files of {}, which no workspace has",
                self.name.as_deref().unwrap_or_default()
            ),
            OrphanRowKind::RunRecord if self.volumes_only => format!(
                "the docker volumes {} of the workspace id {}, which no record holds",
                self.volumes.join(", "),
                self.id.as_deref().unwrap_or_default()
            ),
            OrphanRowKind::RunRecord => format!(
                "{path} ({size}), phase's run record and logs of the workspace id {}, which no record holds",
                self.id.as_deref().unwrap_or_default()
            ),
            OrphanRowKind::ServiceData => format!(
                "{path} ({size}), the service data of the workspace id {}, which no record holds",
                self.id.as_deref().unwrap_or_default()
            ),
            OrphanRowKind::MovedAside => format!(
                "{path} ({size}), an archive that mxv repair moved aside because its pins were gone, with its ignored files"
            ),
            OrphanRowKind::IgnoredFiles => {
                format!("{path} ({size}), the ignored files of an archive that no record names")
            }
            OrphanRowKind::Unrecorded => {
                format!("{path} ({size}), a directory of the archives without its own record")
            }
        };
        let reasons = self.reasons.join("; ");
        match self.state {
            OrphanState::Deleted if self.volumes.is_empty() || self.volumes_only => {
                write!(formatter, "mxv deleted {what}.")
            }
            OrphanState::Deleted => write!(
                formatter,
                "mxv deleted {what}, with the docker volumes {}.",
                self.volumes.join(", ")
            ),
            OrphanState::WouldDelete => write!(formatter, "mxv would delete {what}."),
            OrphanState::Kept => write!(formatter, "mxv kept {what}, because {reasons}."),
            OrphanState::PartlyDeleted if self.deleted.is_empty() => write!(
                formatter,
                "mxv began to delete {what} and stopped, because {reasons}. Part of it may be gone."
            ),
            OrphanState::PartlyDeleted => write!(
                formatter,
                "mxv deleted {} of {what} and then stopped, because {reasons}.",
                self.deleted.join(", ")
            ),
        }
    }
}

impl fmt::Display for RepairResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for warning in &self.warnings {
            writeln!(formatter, "Warning: {warning}.")?;
        }
        let name = self.name.as_deref().unwrap_or_default();
        match self.state {
            RepairState::Unchanged if self.name.is_some() => match &self.repair {
                Some(repair) => write!(
                    formatter,
                    "mxv repair changed nothing, because `{repair}` repairs the records of {name}."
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
                let kept = self.kept.first().map_or("", String::as_str);
                writeln!(
                    formatter,
                    "mxv {moved} the archive of {name} aside to {kept}, because its pins are gone and no restore could bring the workspace back."
                )?;
                if let Some(tar) = self.kept.get(1) {
                    writeln!(formatter, "Its ignored files stay in {tar}.")?;
                }
                write!(
                    formatter,
                    "Nothing is deleted. `mxv repair --orphans --delete-aside` deletes these paths once you no longer need them."
                )
            }
            RepairState::Finished | RepairState::WouldFinish => {
                let dated = self.archive.as_deref().unwrap_or_default();
                let name = self.older.as_deref().unwrap_or(name);
                if self.state == RepairState::Finished {
                    write!(
                        formatter,
                        "mxv finished the older archive of {name} as {dated}. `mxv restore {dated}` brings it back."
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
                    |directory| format!("what the restore had made, such as {directory}"),
                );
                let done = if self.state == RepairState::Undone {
                    "undid"
                } else {
                    "would undo"
                };
                write!(
                    formatter,
                    "mxv {done} the restore of {name} that stopped: it deleted {made}. The archive stays whole, and `mxv restore {name}` brings the workspace back."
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

/// Returns the question that the repair `planned` of `name` asks, or
/// `None` when it changes nothing.
fn question(name: &WorkspaceName, planned: &Repaired) -> Option<String> {
    match planned {
        Repaired::MovedAside { kept, .. } => Some(format!(
            "Move the archive of {name} aside to {}? Its pins are gone, so no restore can bring the workspace back.",
            kept.display()
        )),
        Repaired::Renamed { from, archive } => Some(format!(
            "Finish the older archive of {from} as {}?",
            archive.name
        )),
        Repaired::Deleted(_) => Some(format!(
            "Delete the archive of {name} and its pins? The workspace {name} that the restore rebuilt stays."
        )),
        Repaired::Undone {
            archive,
            directory: true,
        } => Some(format!(
            "Delete what the restore of {name} that stopped made, including {}? The archive stays.",
            archive.path.display()
        )),
        Repaired::Undone { .. } => Some(format!(
            "Delete what the restore of {name} that stopped made? The archive stays."
        )),
        Repaired::Abandoned { .. } => Some(format!(
            "Abandon the archive of {name} that stopped before it deleted any checkout? mxv deletes its record, pins and ignored-files tar, and the workspace stays as it is."
        )),
        Repaired::Unchanged { .. } => None,
    }
}

/// Repairs the records of the name that `args` names, or with
/// `--orphans` deletes what no record names.
pub(crate) fn repair(
    output: &mut Run,
    environment: &Environment,
    args: &RepairArgs,
) -> Result<Prose<RepairResult>, crumbkit::Error> {
    let Some(name) = &args.name else {
        return orphans(output, environment, args);
    };
    let name = parse_name(name)?;
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let dry = output.is_dry_run();
    let planned = workspaces
        .repair(&records, &name, Mode::DryRun)
        .map_err(MxvFailure::from)?;
    let (repaired, finish) = match question(&name, &planned) {
        Some(text) if !dry => {
            output.confirm(args.yes, &text)?;
            // The person confirmed one repair, so the library locks every
            // name it touches, plans the records again, and refuses before
            // anything changes when that plan is another repair.
            let runs = environment.runs()?;
            match Lifecycle::new(&workspaces, &records, &runs)
                .repair(&name, &planned)
                .map_err(MxvFailure::from)?
            {
                Repairing::Done(done) => (done.repaired, done.finish),
                Repairing::Changed => {
                    return Err(MxvFailure::RepairChanged {
                        name: name.to_string(),
                    }
                    .into());
                }
            }
        }
        // A dry run, or a name with nothing to repair, changes nothing, so
        // it takes no lock.
        _ => (planned, None),
    };
    let result = match repaired {
        Repaired::Unchanged { repair } => RepairResult {
            repair: repair.as_ref().map(repair_text),
            ..RepairResult::new(&name, RepairState::Unchanged)
        },
        Repaired::MovedAside { kept, ignored, .. } => RepairResult {
            kept: std::iter::once(kept)
                .chain(ignored)
                .map(|path| path.display().to_string())
                .collect(),
            ..RepairResult::new(
                &name,
                if dry {
                    RepairState::WouldMoveAside
                } else {
                    RepairState::MovedAside
                },
            )
        },
        Repaired::Renamed { from, archive } => {
            // The library held the locks of both names through the finish,
            // so an `mxv new` of the dated name could not make a workspace
            // beside the archive that it marked archived.
            let warnings = finish.map_or_else(Vec::new, |finish| {
                processes::held_sentences(&archive.name, finish.held)
            });
            RepairResult {
                older: Some(from.to_string()),
                archive: Some(archive.name.to_string()),
                warnings,
                ..RepairResult::new(
                    &name,
                    if dry {
                        RepairState::WouldFinish
                    } else {
                        RepairState::Finished
                    },
                )
            }
        }
        Repaired::Deleted(removal) => RepairResult {
            pins: removal
                .archive
                .checkouts
                .iter()
                .map(|checkout| checkout.pin.clone())
                .collect(),
            warnings: removal.warnings,
            ..RepairResult::new(
                &name,
                if dry {
                    RepairState::WouldDelete
                } else {
                    RepairState::Deleted
                },
            )
        },
        Repaired::Undone { archive, directory } => RepairResult {
            directory: directory.then(|| archive.path.display().to_string()),
            ..RepairResult::new(
                &name,
                if dry {
                    RepairState::WouldUndo
                } else {
                    RepairState::Undone
                },
            )
        },
        Repaired::Abandoned { removal, .. } => {
            let (pins, warnings) = removal.map_or_else(
                || (Vec::new(), Vec::new()),
                |removal| {
                    (
                        removal
                            .archive
                            .checkouts
                            .iter()
                            .map(|checkout| checkout.pin.clone())
                            .collect(),
                        removal.warnings,
                    )
                },
            );
            RepairResult {
                pins,
                warnings,
                ..RepairResult::new(
                    &name,
                    if dry {
                        RepairState::WouldAbandon
                    } else {
                        RepairState::Abandoned
                    },
                )
            }
        }
    };
    Ok(Prose::new(result))
}

/// Returns why `mxv repair --orphans` with `args` keeps `kind` without
/// trying to delete it, or `None` when the sweep deletes it. Run files and
/// run records are mxv's and phase's derived state, so the sweep deletes
/// them. Service data belongs to a workspace that is gone, and workspaces
/// are ephemeral, so the sweep deletes it once the person confirms. A moved-aside archive and ignored files hold the only copies of
/// their files, so only `--delete-aside` deletes them, and `--yes` only
/// skips the question.
fn kept_without_sweep(kind: &OrphanKind, args: &RepairArgs) -> Option<&'static str> {
    match kind {
        OrphanKind::RunFiles { .. }
        | OrphanKind::RunRecord { .. }
        | OrphanKind::ServiceData { .. } => None,
        OrphanKind::MovedAside { .. } | OrphanKind::IgnoredFiles if args.delete_aside => None,
        OrphanKind::MovedAside { .. } | OrphanKind::IgnoredFiles => {
            Some("it holds the only copies of its files, so only --delete-aside deletes it")
        }
        OrphanKind::Unrecorded => Some(UNRECORDED),
    }
}

/// Lists what no record names for `mxv repair --orphans`, and deletes
/// what [`kept_without_sweep`] allows after the person confirms.
fn orphans(
    output: &mut Run,
    environment: &Environment,
    args: &RepairArgs,
) -> Result<Prose<RepairResult>, crumbkit::Error> {
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let runs = environment.runs()?;
    let found = workspaces
        .orphans(&records, &runs, args.delete_volumes)
        .map_err(MxvFailure::from)?;
    let mut result = RepairResult::sweep();
    let swept: Vec<&Orphan> = found
        .iter()
        .filter(|orphan| kept_without_sweep(&orphan.kind, args).is_none())
        .collect();
    let dry = output.is_dry_run();
    if !dry && !swept.is_empty() {
        let paths: Vec<String> = swept
            .iter()
            .map(|orphan| orphan.path.display().to_string())
            .collect();
        let mut question = format!("Delete {}, which no record names?", paths.join(", "));
        if swept
            .iter()
            .any(|orphan| matches!(orphan.kind, OrphanKind::RunRecord { .. }))
        {
            question.push_str(
                " phase's sweep first stops the processes and removes the containers, networks and run volumes that each run record names.",
            );
        }
        if swept
            .iter()
            .any(|orphan| matches!(orphan.kind, OrphanKind::ServiceData { .. }))
        {
            question.push_str(" Service data holds a workspace's PostgreSQL databases.");
        }
        output.confirm(args.yes, &question)?;
    }
    // A failure keeps its item, or names what of it is gone, with the error
    // as the reason, and the sweep goes on, so the result still names each
    // item already deleted. The command then exits with the code of the
    // first failure.
    let mut failures = Vec::new();
    for orphan in &found {
        let row = if let Some(why) = kept_without_sweep(&orphan.kind, args) {
            OrphanRow::new(orphan, OrphanState::Kept, vec![why.to_owned()])
        } else if dry {
            OrphanRow::new(orphan, OrphanState::WouldDelete, Vec::new())
        } else {
            match workspaces.sweep_orphan(&records, &runs, orphan, args.delete_volumes) {
                Ok(Swept::Deleted { volumes }) => OrphanRow {
                    volumes,
                    ..OrphanRow::new(orphan, OrphanState::Deleted, Vec::new())
                },
                Ok(Swept::Kept(reasons)) => OrphanRow::new(orphan, OrphanState::Kept, reasons),
                Ok(Swept::PartlyDeleted { deleted, error }) => {
                    let failure = MxvFailure::from(error);
                    let row = OrphanRow {
                        deleted: deleted
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect(),
                        ..OrphanRow::new(
                            orphan,
                            OrphanState::PartlyDeleted,
                            vec![failure.to_string()],
                        )
                    };
                    failures.push(failure.into());
                    row
                }
                Err(error) => {
                    let failure = MxvFailure::from(error);
                    let row = OrphanRow::new(orphan, OrphanState::Kept, vec![failure.to_string()]);
                    failures.push(failure.into());
                    row
                }
            }
        };
        match row.state {
            OrphanState::Deleted | OrphanState::PartlyDeleted => {
                result.state = RepairState::Swept;
            }
            OrphanState::WouldDelete => result.state = RepairState::WouldSweep,
            OrphanState::Kept => {}
        }
        result.orphans.push(row);
    }
    Ok(Prose::with_failures(result, failures))
}
