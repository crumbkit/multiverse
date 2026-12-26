//! The verb `repair`, which repairs the broken records of one name that
//! `mxv list` names `mxv repair NAME` for. The `orphans` module runs
//! `mxv repair --orphans`, and the `result` module holds the document that
//! both print.
//!
//! The library's [`Workspaces::repair`](multiverse::Workspaces::repair)
//! decides what each broken record needs and carries out the move, the
//! rename or the deletion. This module holds the workspace's lock and
//! finishes a renamed archive as `mxv archive -w` finishes one.

use clap::Args;
use crumbkit::{Document, DryRun, Prose, Run, Yes};
use multiverse::health::Repaired;
use multiverse::{Lifecycle, Mode, Repairing, WorkspaceName, in_quotes};

use crate::archive::archives;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::rows::repair_text;
use crate::verbs::{configured, parse_name};

mod orphans;
mod result;
#[cfg(test)]
mod tests;

use self::orphans::orphans;
use self::result::{RepairResult, RepairState};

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

/// Returns the question that the repair `planned` of `name` asks, or
/// `None` when it changes nothing.
fn question(name: &WorkspaceName, planned: &Repaired) -> Option<String> {
    match planned {
        Repaired::MovedAside { kept, .. } => Some(format!(
            "Move the archive of {name} aside to {}? Its pins are gone, so no restore can bring the workspace back.",
            in_quotes(&kept.display())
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
            in_quotes(&archive.path.display())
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
            crate::question::confirm(output, args.yes, &text)?;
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
            other: repair,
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
