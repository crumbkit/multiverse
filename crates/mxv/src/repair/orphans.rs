//! `mxv repair --orphans`, which lists what no record names, asks, and
//! deletes it, and the row that it prints for each item.
//!
//! The library's [`Workspaces::orphans`](multiverse::Workspaces::orphans)
//! finds what no record names, and
//! [`Workspaces::sweep_orphan`](multiverse::Workspaces::sweep_orphan)
//! deletes one item.

use std::fmt;

use crumbkit::{Prose, Run};
use multiverse::health::{Orphan, OrphanKind, Swept, UNRECORDED};
use multiverse::{each_in_quotes, in_quotes, printable};
use schemars::JsonSchema;
use serde::Serialize;

use super::RepairArgs;
use super::result::{RepairResult, RepairState};
use crate::archive::{and_list, archives, counted};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::units::Size;
use crate::verbs::configured;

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
    pub(super) kind: OrphanRowKind,
    /// The directory, the first of a run record's paths, or the first
    /// volume's name.
    pub(super) path: String,
    /// Every path that the sweep deletes for the item, such as a run record
    /// and its logs, or a moved-aside archive and its ignored files. Empty
    /// for an item that is only docker volumes.
    pub(super) paths: Vec<String>,
    /// The workspace name of run files, or null.
    pub(super) name: Option<String>,
    /// The workspace id of a run record or of service data, or null.
    pub(super) id: Option<String>,
    /// What the sweep did with it, or would do on a dry run.
    pub(super) state: OrphanState,
    /// The bytes that deleting it frees.
    pub(super) size: Size,
    /// Why it stays, or why its deletion stopped, one sentence for each
    /// reason, such as that only --delete-aside deletes it. Empty when it
    /// is deleted.
    pub(super) reasons: Vec<String>,
    /// The item's paths that a deletion that stopped deleted. Empty unless
    /// the state is `partly_deleted`.
    pub(super) deleted: Vec<String>,
    /// The docker volumes of a run record that `--delete-volumes` lists,
    /// or those that it deleted.
    pub(super) volumes: Vec<String>,
}

impl OrphanRow {
    /// Returns the row of `orphan` in `state`, kept for `reasons`.
    fn new(orphan: &Orphan, state: OrphanState, reasons: Vec<String>) -> Self {
        let (kind, name, id) = match &orphan.kind {
            OrphanKind::RunFiles { name } => {
                (OrphanRowKind::RunFiles, Some(name.to_string()), None)
            }
            OrphanKind::RunRecord { id, .. } => {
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
            paths: (orphan.paths().iter())
                .map(|path| path.display().to_string())
                .collect(),
            name,
            id,
            state,
            size: Size(orphan.bytes),
            reasons,
            deleted: Vec::new(),
            volumes: orphan.volumes().to_vec(),
        }
    }

    /// Returns what the item is, and the clause that follows its size.
    fn described(&self) -> (String, &'static str) {
        let id = self.id.as_deref().unwrap_or_default();
        match self.kind {
            OrphanRowKind::RunFiles => (
                format!(
                    "the run files of {}",
                    self.name.as_deref().unwrap_or_default()
                ),
                ", which no workspace has",
            ),
            OrphanRowKind::RunRecord => (
                format!("phase's run record and logs of the workspace id {id}"),
                ", which no record holds",
            ),
            OrphanRowKind::ServiceData => (
                format!("the service data of the workspace id {id}"),
                ", which no record holds",
            ),
            OrphanRowKind::MovedAside => (
                "an archive that mxv repair moved aside because its pins were gone".to_owned(),
                ", with its ignored files",
            ),
            OrphanRowKind::IgnoredFiles => (
                "the ignored files of an archive that no record names".to_owned(),
                "",
            ),
            OrphanRowKind::Unrecorded => (
                "a directory of the archives without its own record".to_owned(),
                "",
            ),
        }
    }
}

/// An item with one path is one sentence that names it. Any other item is a
/// sentence that ends in a colon, and then each path and each docker volume
/// on its own line, however many there are, because a person confirms the
/// deletion by these lines.
impl fmt::Display for OrphanRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size = self.size;
        let (item, clause) = self.described();
        let (volumes, data) = if self.volumes.len() == 1 {
            ("docker volume", "the data in it")
        } else {
            ("docker volumes", "the data in them")
        };
        let (what, comma, end) = match (self.paths.as_slice(), self.volumes.as_slice()) {
            ([path], []) => (
                format!("{} ({size}), {item}{clause}", in_quotes(&path)),
                "",
                ".".to_owned(),
            ),
            (paths, names) => {
                let what = if paths.is_empty() {
                    let id = printable(self.id.as_deref().unwrap_or_default());
                    format!("the {volumes} of the workspace id {id}{clause}, and {data}")
                } else if names.is_empty() {
                    format!("{item} ({size}){clause}")
                } else {
                    format!("{item} ({size}){clause}, with its {volumes} and {data}")
                };
                let lines = (paths.iter().map(|path| format!("\n  {}", in_quotes(path)))).chain(
                    names
                        .iter()
                        .map(|name| format!("\n  docker volume {}", in_quotes(&name))),
                );
                (what, ",", format!(":{}", lines.collect::<String>()))
            }
        };
        let reasons: Vec<String> = self.reasons.iter().map(|text| printable(text)).collect();
        let reasons = reasons.join("; ");
        match self.state {
            OrphanState::Deleted => write!(formatter, "mxv deleted {what}{end}"),
            OrphanState::WouldDelete => write!(formatter, "mxv would delete {what}{end}"),
            OrphanState::Kept => write!(formatter, "mxv kept {what}, because {reasons}{end}"),
            OrphanState::PartlyDeleted if self.deleted.is_empty() => write!(
                formatter,
                "mxv began to delete {what}{comma} and stopped, because {reasons}. Part of it may be gone{end}"
            ),
            OrphanState::PartlyDeleted => write!(
                formatter,
                "mxv deleted {} of {what}{comma} and then stopped, because {reasons}{end}",
                each_in_quotes(&self.deleted, ", ")
            ),
        }
    }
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

/// Returns the question that `mxv repair --orphans` asks before it deletes
/// `swept`: the lines that a dry run prints for them, which name every path
/// and every docker volume, and last the counts, which stay on the screen
/// when a long list scrolls.
fn sweep_question(swept: &[&Orphan]) -> String {
    let mut lines: Vec<String> = swept
        .iter()
        .map(|orphan| OrphanRow::new(orphan, OrphanState::WouldDelete, Vec::new()).to_string())
        .collect();
    if swept
        .iter()
        .any(|orphan| matches!(orphan.kind, OrphanKind::RunRecord { .. }))
    {
        lines.push("phase's sweep first stops the processes and removes the containers, networks and run volumes that each run record names.".to_owned());
    }
    let data: Vec<multiverse::ServiceData> = swept
        .iter()
        .filter(|orphan| matches!(orphan.kind, OrphanKind::ServiceData { .. }))
        .map(|orphan| multiverse::ServiceData::at(orphan.path.clone()))
        .collect();
    if !data.is_empty() {
        let servers = multiverse::ServiceData::servers_named(
            data.iter().any(multiverse::ServiceData::holds_postgres),
            data.iter().any(multiverse::ServiceData::holds_mysql),
        );
        lines.push(format!(
            "Service data holds a workspace's {servers} databases."
        ));
    }
    let paths = swept.iter().map(|orphan| orphan.paths().len()).sum();
    let volumes = swept.iter().map(|orphan| orphan.volumes().len()).sum();
    let counts: Vec<String> = [
        (paths, "path", "paths"),
        (volumes, "docker volume", "docker volumes"),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| counted(count, one, many))
    .collect();
    lines.push(format!("Delete {}?", and_list(&counts)));
    lines.join("\n")
}

/// Lists what no record names for `mxv repair --orphans`, and deletes
/// what [`kept_without_sweep`] allows after the person confirms.
pub(super) fn orphans(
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
        crate::question::confirm(output, args.yes, &sweep_question(&swept))?;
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
            match workspaces.sweep_orphan(&records, &runs, orphan) {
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
