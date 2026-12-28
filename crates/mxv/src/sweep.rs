//! The verb `sweep`, which archives the workspaces whose change has
//! merged, and the sweep that `mxv new` runs first.
//!
//! The library in [`multiverse`] decides whether a change has merged
//! ([`Workspaces::merge_verdict`]) and advances a board mount. This module
//! archives each merged workspace without a question, because the verdict
//! proved the change merged, and measures the space that the archive freed.
//! [`row`] holds the row that it prints for each workspace that it
//! considered.

use std::process::ExitCode;
use std::time::Duration;

use crumbkit::{Document, DryRun, Listing, Run, Yes};
use multiverse::{GitHub, Verdict, Workspace, WorkspaceState, each_in_quotes};

use crate::archive::{self, ArchiveArgs};
use crate::caller::Caller;
use crate::calls;
use crate::cli::{NewArgs, SweepArgs};
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next;
use crate::proxy::{self, Served};
use crate::verbs::{self, configured};

mod row;
#[cfg(test)]
mod tests;

pub(crate) use row::{Summary, SweepRow, SweepState};
use row::{planned_before_new, steps};

/// The document that `mxv sweep` prints.
pub(crate) const SWEEP: Document<Listing<SweepRow>> = Document::new(
    "mxv",
    "sweep",
    1,
    "Each live workspace that the run considered, whether it archived the workspace, would archive it on a dry run, or kept it for the reason that the row gives, and the bytes that each archive freed.",
)
.when_empty("no live workspace exists");

impl ArchiveArgs {
    /// Returns the arguments with which `mxv sweep` archives the workspace
    /// `name` without a question, deleting its docker volumes and stopping
    /// its units.
    pub(crate) fn unattended(name: &str) -> Self {
        Self {
            name: None,
            workspace: Some(name.to_owned()),
            force: false,
            delete_volumes: true,
            dry_run: DryRun::default(),
            yes: Yes::default(),
            unattended: true,
            keeps_units: false,
            keeps_test_output: false,
        }
    }
}

/// Runs `mxv new`, which first archives the merged workspaces, or names them
/// on a dry run, unless `--no-sweep` is given, and prints its result.
pub(crate) fn new(
    output: Run,
    environment: &Environment,
    args: &NewArgs,
    caller: &Caller,
) -> ExitCode {
    proxy::serving(
        output,
        |output, served| {
            if !args.no_sweep {
                match before_new(output, environment, &args.name, served) {
                    Ok(note) => crate::say(&note),
                    Err(error) => {
                        crate::warn(&[format!("mxv could not sweep merged workspaces: {error}")])
                    }
                }
            }
            caller.told(verbs::new(output, environment, args))
        },
        |output, result| crumbkit::finish(output, verbs::NEW, result),
    )
}

/// Runs `mxv sweep` and prints its result.
pub(crate) fn run(
    output: Run,
    environment: &Environment,
    args: &SweepArgs,
    caller: &Caller,
) -> ExitCode {
    proxy::serving(
        output,
        |output, served| caller.told(sweep(output, environment, args, served)),
        |output, result| crumbkit::finish(output, SWEEP, result),
    )
}

/// Archives the merged workspaces, or lists them on a dry run, and prints a
/// row for each live workspace.
pub(crate) fn sweep(
    output: &mut Run,
    environment: &Environment,
    args: &SweepArgs,
    served: &mut Served,
) -> Result<Listing<SweepRow>, crumbkit::Error> {
    let planned = output.is_dry_run();
    let verdicts = verdicts(environment, None, None)?.found;
    let merged: Vec<&str> = verdicts
        .iter()
        .filter(|(_, verdict)| *verdict == Verdict::Merged)
        .map(|(workspace, _)| workspace.name.as_str())
        .collect();
    if !planned && !merged.is_empty() {
        crate::question::confirm(
            output,
            args.yes,
            &format!(
                "Archive the merged workspaces {}? Each archive deletes the workspace's directory, build output and docker volumes.",
                merged.join(", ")
            ),
        )?;
    }
    let (rows, summary) = archive_merged(output, environment, verdicts, planned, served)?;
    let steps = steps(&rows);
    let listing = Listing::from_all(rows, None).note(crumbkit::Lines::new(summary.lines()));
    Ok(next::with(listing, steps))
}

/// Archives each merged workspace without a question, as `mxv new` does
/// before it makes a workspace, and returns the lines of the note that names
/// each workspace that it archived and what it freed, or no line when it
/// archived nothing. A dry run decides the same workspaces, archives none,
/// and returns the lines of [`planned_before_new`]. Both keep the workspace
/// `named`, the name that `mxv new` was given, so that `mxv new` refuses a
/// name that a workspace holds as it does without the sweep.
pub(crate) fn before_new(
    output: &mut Run,
    environment: &Environment,
    named: &str,
    served: &mut Served,
) -> Result<Vec<String>, crumbkit::Error> {
    let planned = output.is_dry_run();
    let Verdicts { found, unchecked } =
        verdicts(environment, Some(BEFORE_NEW_BUDGET), Some(named))?;
    let (rows, summary) = archive_merged(output, environment, found, planned, served)?;
    if planned {
        return Ok(planned_before_new(&rows, &summary, unchecked));
    }
    let archived = rows.iter().any(|row| row.state == SweepState::Archived);
    Ok(if archived {
        summary.lines()
    } else {
        Vec::new()
    })
}

/// The time after which the sweep before `mxv new` starts no new decision.
/// A decision that has started runs to the end, within the deadlines of its
/// fetch and its `gh` call. A workspace that the sweep reaches after this
/// time stays, and `mxv sweep` decides it later.
const BEFORE_NEW_BUDGET: Duration = Duration::from_secs(45);

/// Returns whether the change of `workspace` has merged, as `mxv sweep`
/// decides it, with the fetch and `gh` deadlines of
/// [`Workspaces::merge_verdict`]. A workspace that mxv cannot read is
/// unchecked, and the verdict says why.
pub(crate) fn verdict(
    workspaces: &multiverse::Workspaces<multiverse::Git>,
    github: &GitHub,
    workspace: &Workspace,
) -> Verdict {
    workspaces
        .merge_verdict(workspace, github)
        .unwrap_or_else(|error| Verdict::Unchecked(format!("mxv could not read it: {error}")))
}

/// What a sweep decided about the live workspaces.
struct Verdicts {
    /// Each live workspace with whether its change has merged.
    found: Vec<(Workspace, Verdict)>,
    /// How many of them the sweep keeps because it had no time to check
    /// them.
    unchecked: usize,
}

/// Returns each live workspace with whether its change has merged. It
/// starts no new decision once `budget` has passed, and it keeps the
/// workspace `named` without deciding it.
fn verdicts(
    environment: &Environment,
    budget: Option<Duration>,
    named: Option<&str>,
) -> Result<Verdicts, crumbkit::Error> {
    let started = clock::now();
    let workspaces = configured(environment)?;
    let records = workspaces.list().map_err(MxvFailure::from)?;
    let github = GitHub::on_path(environment.caller().path_dirs());
    Ok(decide(
        records.workspaces,
        named,
        || budget.is_some_and(|budget| started.elapsed() > budget),
        |workspace| verdict(&workspaces, &github, workspace),
    ))
}

/// Returns what `verdict` says of each live workspace of `workspaces`. It
/// asks no more once `out_of_time` returns true, and it keeps the workspace
/// `named` without asking.
fn decide(
    workspaces: Vec<Workspace>,
    named: Option<&str>,
    out_of_time: impl Fn() -> bool,
    verdict: impl Fn(&Workspace) -> Verdict,
) -> Verdicts {
    let mut found = Vec::new();
    let mut unchecked = 0;
    for workspace in workspaces
        .into_iter()
        .filter(|workspace| workspace.state() == WorkspaceState::Live)
    {
        if named == Some(workspace.name.as_str()) {
            found.push((workspace, Verdict::Kept("`mxv new` names it".to_owned())));
            continue;
        }
        if out_of_time() {
            unchecked += 1;
            found.push((
                workspace,
                Verdict::Kept("mxv ran out of time to check it".to_owned()),
            ));
            continue;
        }
        let verdict = verdict(&workspace);
        found.push((workspace, verdict));
    }
    Verdicts { found, unchecked }
}

/// Archives each merged workspace of `verdicts`, or reports it on a dry
/// run, and returns the rows with their summary.
fn archive_merged(
    output: &mut Run,
    environment: &Environment,
    verdicts: Vec<(Workspace, Verdict)>,
    planned: bool,
    served: &mut Served,
) -> Result<(Vec<SweepRow>, Summary), crumbkit::Error> {
    let workspaces = configured(environment)?;
    let mut rows = Vec::new();
    let mut freed: u64 = 0;
    let mut archived = 0;
    let mut restorable = Vec::new();
    for (workspace, verdict) in verdicts {
        match verdict {
            Verdict::Merged => {}
            Verdict::Kept(reason) | Verdict::Unchecked(reason) => {
                rows.push(SweepRow::kept(&workspace, reason));
                continue;
            }
        }
        let bytes = workspaces
            .disk_usage(&workspace)
            .map_or(0, |usage| usage.bytes);
        if planned {
            freed = freed.saturating_add(bytes);
            archived += 1;
            rows.push(SweepRow::new(&workspace, SweepState::WouldArchive, bytes));
            continue;
        }
        let args = ArchiveArgs::unattended(name_of(&workspace));
        let row = match archive_one(output, environment, &workspace, bytes, &args, served) {
            Ok(row) => row,
            Err(error) => SweepRow::kept(&workspace, format!("the archive failed: {error}")),
        };
        if row.state == SweepState::Archived {
            freed = freed.saturating_add(bytes);
            archived += 1;
            if row.reason.is_none() {
                restorable.push((row.name.clone(), bytes));
            }
        }
        rows.push(row);
    }
    Ok((
        rows,
        Summary {
            archived,
            freed,
            planned,
            restorable,
        },
    ))
}

/// Returns the name of `workspace` as text.
fn name_of(workspace: &Workspace) -> &str {
    workspace.name.as_str()
}

/// Archives `workspace`, whose directory takes `bytes`, with `args`, then
/// updates its board mounts, and returns its row, or the archive's error
/// when it kept the workspace. `mxv sweep` passes the arguments of
/// [`ArchiveArgs::unattended`], and `mxv clean` also those of
/// [`ArchiveArgs::idle`].
///
/// An archive that fails while the workspace's directory exists keeps the
/// workspace. An archive that fails after it deleted the directory still
/// counts as an archive, because the workspace is gone, so its board
/// mounts are updated and the row names the failure and the command that
/// finishes the archive.
pub(crate) fn archive_one(
    output: &mut Run,
    environment: &Environment,
    workspace: &Workspace,
    bytes: u64,
    args: &ArchiveArgs,
    served: &mut Served,
) -> Result<SweepRow, crumbkit::Error> {
    let name = workspace.name.as_str();
    let mut earlier = None;
    let mut row = match archive::archive(output, environment, args, served) {
        Ok(result) => {
            let result = result.value();
            earlier = (result.earlier_archive()).map(|to| archive::moved(name, to));
            if result.already_archived() {
                return Ok(SweepRow::new(workspace, SweepState::AlreadyArchived, 0));
            }
            let mut row = SweepRow::new(workspace, SweepState::Archived, bytes);
            row.uncommitted = result.uncommitted_folders();
            row.warnings = result.warnings().to_vec();
            row
        }
        Err(error) if workspace.path.exists() => return Err(error),
        Err(error) => SweepRow {
            reason: Some(format!(
                "the archive deleted the directory and then failed: {error}; {} finishes it",
                calls::ticked(&calls::archive(name))
            )),
            ..SweepRow::new(workspace, SweepState::Archived, bytes)
        },
    };
    let mut notes: Vec<String> = row
        .warnings
        .iter()
        .map(|warning| format!("{name}: {warning}"))
        .collect();
    notes.extend(row.reason.clone().map(|reason| format!("{name}: {reason}")));
    notes.extend(earlier);
    if !row.uncommitted.is_empty() {
        notes.push(format!(
            "the archive of {name} kept uncommitted work of {} as work-in-progress commits; {} puts it back",
            each_in_quotes(&row.uncommitted, ", "),
            calls::ticked(&calls::restore(name))
        ));
    }
    crate::warn(&notes);
    row.update_board_mounts(workspace);
    Ok(row)
}

/// Returns the command that runs the update of `mount` again, between
/// backticks, or its name alone when the board or the mount cannot print.
pub(crate) fn retry(mount: &multiverse::BoardMount) -> String {
    let words: [&dyn crate::command::Word; 5] =
        [&"-C", &mount.board, &"mount", &"update", &mount.path];
    crate::command::pasted(crate::command::line("board", &words), "board mount update")
}
