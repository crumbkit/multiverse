//! `mxv clean orphans`, which lists what no record names, asks, and
//! deletes it.
//!
//! The library's [`Workspaces::orphans`](multiverse::Workspaces::orphans)
//! finds what no record names, and
//! [`Workspaces::sweep_orphan`](multiverse::Workspaces::sweep_orphan)
//! deletes one item.

use crumbkit::{Batch, Run, Yes};
use multiverse::health::{Orphan, OrphanKind, Swept, UNRECORDED};
use multiverse::{each_in_quotes, in_quotes};

use super::row::{CleanRow, CleanState};
use crate::archive::{archives, counted};
use crate::caller::Caller;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::units::Size;
use crate::verbs::configured;

/// Returns a short description of `kind` and the clause following its size.
fn described(kind: &OrphanKind) -> (String, &'static str) {
    match kind {
        OrphanKind::RunFiles { name } => (
            format!("the run files of {name}"),
            ", which no workspace has",
        ),
        OrphanKind::RunRecord { id, .. } => (
            format!("phase's run record and logs of the workspace id {id}"),
            ", which no record holds",
        ),
        OrphanKind::ServiceData { id } => (
            format!("the service data of the workspace id {id}"),
            ", which no record holds",
        ),
        OrphanKind::MovedAside { .. } => (
            "an archive that an earlier version of mxv moved aside because its pins were gone"
                .to_owned(),
            "",
        ),
        OrphanKind::Unrecorded => (
            "a directory of the archives without its own record".to_owned(),
            "",
        ),
    }
}

/// Formats one orphan line for the confirmation prompt.
fn prompt_line(orphan: &Orphan) -> String {
    let size = Size(orphan.bytes);
    let (item, clause) = described(&orphan.kind);
    let paths: Vec<String> = orphan
        .paths()
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    match paths.as_slice() {
        [path] => format!(
            "mxv would delete {} ({size}), {item}{clause}.",
            in_quotes(path)
        ),
        paths => {
            let lines: String = paths
                .iter()
                .map(|path| format!("\n  {}", in_quotes(path)))
                .collect();
            format!("mxv would delete {item} ({size}){clause}:{lines}")
        }
    }
}

/// Returns why `mxv clean orphans` keeps `kind` without trying to delete
/// it, or `None` when the sweep deletes it.
const fn kept_without_sweep(kind: &OrphanKind, delete_aside: bool) -> Option<&'static str> {
    match kind {
        OrphanKind::RunFiles { .. }
        | OrphanKind::RunRecord { .. }
        | OrphanKind::ServiceData { .. } => None,
        OrphanKind::MovedAside { .. } if delete_aside => None,
        OrphanKind::MovedAside { .. } => {
            Some("it holds the only copies of its files, so only --delete-aside deletes it")
        }
        OrphanKind::Unrecorded => Some(UNRECORDED),
    }
}

/// Returns the question that `mxv clean orphans` asks before deleting `swept`.
fn sweep_question(swept: &[&Orphan]) -> String {
    let mut lines: Vec<String> = swept.iter().map(|orphan| prompt_line(orphan)).collect();
    if swept
        .iter()
        .any(|orphan| matches!(orphan.kind, OrphanKind::RunRecord { .. }))
    {
        lines
            .push("phase's sweep first stops the processes that each run record names.".to_owned());
    }
    let data: Vec<multiverse::ServiceData> = swept
        .iter()
        .filter(|orphan| matches!(orphan.kind, OrphanKind::ServiceData { .. }))
        .map(|orphan| multiverse::ServiceData::at(orphan.path.clone()))
        .collect();
    if let Some(servers) = multiverse::ServiceData::servers_named(
        data.iter().any(multiverse::ServiceData::holds_postgres),
        data.iter().any(multiverse::ServiceData::holds_mysql),
    ) {
        lines.push(format!(
            "Service data holds a workspace's {servers} databases."
        ));
    }
    let paths = swept.iter().map(|orphan| orphan.paths().len()).sum();
    lines.push(format!("Delete {}?", counted(paths, "path", "paths")));
    lines.join("\n")
}

/// Builds a [`CleanRow`] for `orphan` in `state`.
fn row_of(orphan: &Orphan, state: CleanState, freed: u64, reason: String) -> CleanRow {
    let mut row = CleanRow::plain(
        orphan.path.display().to_string(),
        state,
        freed,
        Some(reason),
    );
    row.paths = orphan
        .paths()
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    row
}

/// Lists what no record names for `mxv clean orphans`, and deletes what
/// [`kept_without_sweep`] allows after the person confirms.
pub(super) fn run(
    output: &mut Run,
    environment: &Environment,
    delete_aside: bool,
    yes: Yes,
    caller: &Caller,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let runs = environment.runs()?;
    let found = workspaces
        .orphans(&records, &runs)
        .map_err(MxvFailure::from)?;
    let swept: Vec<&Orphan> = found
        .iter()
        .filter(|orphan| kept_without_sweep(&orphan.kind, delete_aside).is_none())
        .collect();
    let dry = output.is_dry_run();
    if !dry && !swept.is_empty() {
        crate::question::confirm(output, yes, &sweep_question(&swept))?;
    }
    let keys: Vec<String> = found
        .iter()
        .map(|orphan| orphan.path.display().to_string())
        .collect();
    let mut batch = Batch::new(&keys);
    let mut freed = 0_u64;
    let mut deleted_count = 0_usize;
    let mut partly_deleted = false;
    for orphan in &found {
        let (kind_desc, clause) = described(&orphan.kind);
        let paths: Vec<String> = orphan
            .paths()
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let base_desc = if paths.len() > 1 {
            format!(
                "{kind_desc}{clause} (paths: {})",
                each_in_quotes(&paths, ", ")
            )
        } else {
            format!("{kind_desc}{clause}")
        };
        if let Some(why) = kept_without_sweep(&orphan.kind, delete_aside) {
            batch.push(Ok(row_of(
                orphan,
                CleanState::Kept,
                0,
                format!("{base_desc}; {why}"),
            )));
            continue;
        }
        if dry {
            freed = freed.saturating_add(orphan.bytes);
            deleted_count += 1;
            batch.push(Ok(row_of(
                orphan,
                CleanState::WouldDelete,
                orphan.bytes,
                base_desc,
            )));
            continue;
        }
        match workspaces.sweep_orphan(&records, &runs, orphan) {
            Ok(Swept::Deleted) => {
                freed = freed.saturating_add(orphan.bytes);
                deleted_count += 1;
                batch.push(Ok(row_of(
                    orphan,
                    CleanState::Deleted,
                    orphan.bytes,
                    base_desc,
                )));
            }
            Ok(Swept::Kept(reasons)) => {
                batch.push(Ok(row_of(
                    orphan,
                    CleanState::Kept,
                    0,
                    format!("{base_desc}; {}", reasons.join("; ")),
                )));
            }
            Ok(Swept::PartlyDeleted { deleted, error }) => {
                partly_deleted = true;
                let failure = MxvFailure::from(error);
                let gone: Vec<String> = deleted
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect();
                let warning = if gone.is_empty() {
                    format!(
                        "mxv began deleting {} before stopping, and part of it may be gone: {failure}",
                        in_quotes(&orphan.path.display())
                    )
                } else {
                    format!(
                        "mxv deleted {} before stopping, and part of the remaining paths may be gone: {failure}",
                        each_in_quotes(&gone, ", ")
                    )
                };
                crate::warn(&[warning]);
                batch.push(caller.told(Err(failure.into())));
            }
            Err(error) => {
                batch.push(caller.told(Err(MxvFailure::from(error).into())));
            }
        }
    }
    let note = if found.is_empty() {
        "mxv found nothing that no record names, so it changed nothing.".to_owned()
    } else if deleted_count == 0 && partly_deleted {
        "mxv stopped partway while deleting orphans; part of a path may already be gone.".to_owned()
    } else if deleted_count == 0 {
        "mxv deleted nothing.".to_owned()
    } else {
        let verb = if dry { "would free" } else { "freed" };
        let tail = if partly_deleted {
            " Another item stopped partway; part of it may already be gone."
        } else {
            ""
        };
        format!(
            "mxv {verb} {} across {}.{tail}",
            Size(freed),
            counted(deleted_count, "orphan item", "orphan items")
        )
    };
    Ok(batch.note(crate::question::lines(&note)))
}
