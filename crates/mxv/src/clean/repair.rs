//! The repair pass of `mxv clean --all`. It finishes each archive that
//! stopped partway, as `mxv archive -w NAME` finishes it, and deletes the
//! derived state that `mxv repair --orphans` deletes without data loss:
//! the run files of a name that no workspace has, and phase's run record
//! and logs of a workspace id that no record holds. It leaves what only a
//! person can decide about, such as the service data of a removed
//! workspace, an archive moved aside, and a broken record that `mxv list`
//! names `mxv repair NAME` for, and the summary names their space and the
//! command that frees it.

use multiverse::health::{self, Orphan, OrphanKind, Repair, Swept};
use multiverse::in_quotes;
use multiverse::{Git, Workspaces};

use super::{CleanRow, CleanState};
use crate::archive::{self, ArchiveArgs};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::units::Size;

/// What the repair pass plans.
#[derive(Default)]
pub(crate) struct Repairs {
    /// The names of the archives that stopped partway and that
    /// `mxv archive -w NAME` finishes.
    finish: Vec<String>,
    /// The leftovers that are mxv's or phase's derived state.
    derived: Vec<Orphan>,
    /// The leftovers that only a person may delete.
    person: Vec<Orphan>,
    /// The command that repairs each other broken record, such as
    /// `mxv repair docs`.
    broken: Vec<String>,
}

impl Repairs {
    /// Returns whether the pass finishes the archive of the workspace
    /// `name`, which then leaves no workspace of that name to clean.
    pub(super) fn finishes(&self, name: &str) -> bool {
        self.finish.iter().any(|finish| finish == name)
    }

    /// Returns the bytes that the derived state takes, which the pass
    /// deletes.
    pub(super) fn derived_bytes(&self) -> u64 {
        self.derived
            .iter()
            .fold(0_u64, |sum, orphan| sum.saturating_add(orphan.bytes))
    }

    /// Returns the sentences of the question of `mxv clean` about what the
    /// pass changes.
    pub(super) fn question_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.finish.is_empty() {
            lines.push(format!(
                "Finish the archives that stopped partway, as mxv archive -w finishes them: {}.",
                self.finish.join(", ")
            ));
        }
        if !self.derived.is_empty() {
            lines.push(format!(
                "Delete {} of run files and phase run records that no record names.",
                Size(self.derived_bytes())
            ));
        }
        lines
    }

    /// Returns the lines of the summary about what waits on a person: the
    /// leftovers that `mxv repair --orphans` lists and does not delete
    /// without a person, and the broken records that another command
    /// repairs.
    pub(super) fn person_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if !self.person.is_empty() {
            let bytes = self
                .person
                .iter()
                .fold(0_u64, |sum, orphan| sum.saturating_add(orphan.bytes));
            let count = |wanted: fn(&OrphanKind) -> bool| {
                self.person
                    .iter()
                    .filter(|orphan| wanted(&orphan.kind))
                    .count()
            };
            let parts: Vec<String> = [
                (
                    count(|kind| matches!(kind, OrphanKind::ServiceData { .. })),
                    "service data of 1 removed workspace",
                    "service data of {} removed workspaces",
                ),
                (
                    count(|kind| matches!(kind, OrphanKind::MovedAside { .. })),
                    "1 archive moved aside",
                    "{} archives moved aside",
                ),
                (
                    count(|kind| matches!(kind, OrphanKind::IgnoredFiles)),
                    "the ignored files of 1 archive that no record names",
                    "the ignored files of {} archives that no record names",
                ),
                (
                    count(|kind| matches!(kind, OrphanKind::Unrecorded)),
                    "1 directory without a record of its own",
                    "{} directories without a record of their own",
                ),
            ]
            .into_iter()
            .filter(|(count, ..)| *count > 0)
            .map(|(count, one, many)| {
                if count == 1 {
                    one.to_owned()
                } else {
                    many.replace("{}", &count.to_string())
                }
            })
            .collect();
            lines.push(format!(
                "mxv repair --orphans lists {} more that only a person can approve deleting: {}.",
                Size(bytes),
                archive::and_list(&parts)
            ));
        }
        if !self.broken.is_empty() {
            lines.push(format!(
                "mxv list names {} that mxv clean leaves to a person: run {}.",
                archive::counted(self.broken.len(), "broken record", "broken records"),
                archive::and_list(&self.broken)
            ));
        }
        lines
    }
}

/// Returns what the repair pass would do: the archives that stopped
/// partway, from the broken records that `mxv list` shows, and the
/// leftovers that `mxv repair --orphans` lists.
pub(super) fn plan(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
) -> Result<Repairs, crumbkit::Error> {
    let records = workspaces.list().map_err(MxvFailure::from)?;
    let archives = archive::archives(environment)?;
    let archived = archives.list().map_err(MxvFailure::from)?;
    let found = health::classify(&Git, &records, &archived);
    let mut repairs = Repairs::default();
    for broken in found.workspaces.iter().chain(&found.archives) {
        match &broken.repair {
            Some(Repair::Archive(name)) => {
                let name = name.to_string();
                if !repairs.finish.contains(&name) {
                    repairs.finish.push(name);
                }
            }
            repair => {
                let command = match repair {
                    Some(Repair::Remove(name)) => format!("`mxv remove {name}`"),
                    Some(Repair::Repair(name)) => format!("`mxv repair {name}`"),
                    Some(Repair::MoveAside(path)) => {
                        format!(
                            "nothing, and move {} aside by hand",
                            in_quotes(&path.display())
                        )
                    }
                    Some(Repair::Archive(_)) | None => format!("`mxv repair {}`", broken.name),
                };
                if !repairs.broken.contains(&command) {
                    repairs.broken.push(command);
                }
            }
        }
    }
    // The listing refuses while a record cannot be read, because that
    // record may name what looks orphaned. The broken record then stands
    // in the summary, and the pass deletes nothing.
    let runs = environment.runs()?;
    if let Ok(orphans) = workspaces.orphans(&archives, &runs, false) {
        for orphan in orphans {
            match orphan.kind {
                OrphanKind::RunFiles { .. } | OrphanKind::RunRecord { .. } => {
                    repairs.derived.push(orphan);
                }
                OrphanKind::ServiceData { .. }
                | OrphanKind::MovedAside { .. }
                | OrphanKind::IgnoredFiles
                | OrphanKind::Unrecorded => repairs.person.push(orphan),
            }
        }
    }
    Ok(repairs)
}

/// Returns the row of the archive `name` in `state`, with `reason`.
fn finish_row(name: &str, state: CleanState, reason: String) -> CleanRow {
    CleanRow {
        name: name.to_owned(),
        state,
        freed: Size(0),
        disposable: Size(0),
        modified: None,
        reason: Some(reason),
        warnings: None,
        paths: Vec::new(),
        skipped: Vec::new(),
        manifest_paths: Vec::new(),
    }
}

/// The rows of the repair pass, each with its key, and the bytes that its
/// deletions freed.
type Repaired = (Vec<(String, Result<CleanRow, crumbkit::Error>)>, u64);

/// Runs the repair pass that `repairs` planned, or reports it on a dry
/// run, and returns a row for each archive that it finished, a failure for
/// each archive or leftover that it could not finish or delete, and the
/// bytes that the deletions freed.
pub(super) fn run(
    output: &mut crumbkit::Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    repairs: &Repairs,
    planned: bool,
    served: &mut Served,
) -> Repaired {
    let mut rows = Vec::new();
    for name in &repairs.finish {
        let result = if planned {
            Ok(finish_row(
                name,
                CleanState::WouldFinish,
                format!(
                    "the archive stopped before it finished; mxv archive -w {name} finishes it"
                ),
            ))
        } else {
            archive::archive(output, environment, &ArchiveArgs::idle(name), served).map(|_| {
                finish_row(
                    name,
                    CleanState::Finished,
                    format!(
                        "the archive had stopped before it finished, and mxv finished it as mxv archive -w {name} does"
                    ),
                )
            })
        };
        rows.push((name.clone(), result));
    }
    if planned {
        return (rows, repairs.derived_bytes());
    }
    let mut freed: u64 = 0;
    let swept = archive::archives(environment).and_then(|archives| {
        let runs = environment.runs()?;
        Ok((archives, runs))
    });
    let (archives, runs) = match swept {
        Ok(found) => found,
        Err(failure) => {
            if !repairs.derived.is_empty() {
                rows.push(("repair --orphans".to_owned(), Err(failure.into())));
            }
            return (rows, freed);
        }
    };
    for orphan in &repairs.derived {
        let failure = match workspaces.sweep_orphan(&archives, &runs, orphan) {
            Ok(Swept::Deleted { .. }) => {
                freed = freed.saturating_add(orphan.bytes);
                continue;
            }
            Ok(Swept::Kept(_)) => continue,
            Ok(Swept::PartlyDeleted { error, .. }) | Err(error) => MxvFailure::from(error),
        };
        rows.push((orphan.path.display().to_string(), Err(failure.into())));
    }
    (rows, freed)
}
