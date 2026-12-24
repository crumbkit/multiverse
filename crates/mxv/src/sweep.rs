//! The verb `sweep`, which archives the workspaces whose change has
//! merged, and the sweep that `mxv new` runs first.
//!
//! The library in [`multiverse`] decides whether a change has merged
//! ([`Workspaces::merge_verdict`]) and advances a board mount. This module
//! archives each merged workspace without a question, because the verdict
//! proved the change merged, measures the space that the archive freed, and
//! prints one row for each workspace that it considered.

use std::process::ExitCode;
use std::time::Duration;

use crumbkit::{Call, Document, DryRun, Listing, Recovery, Row, Run, Yes};
use multiverse::{
    GitHub, Verdict, Workspace, WorkspaceState, each_in_quotes, in_quotes, update_board_mount,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::archive::{self, ArchiveArgs};
use crate::caller::Caller;
use crate::calls;
use crate::cli::{NewArgs, SweepArgs};
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next::{self, Next};
use crate::proxy::{self, Served};
use crate::units::Size;
use crate::verbs::{self, configured};

#[cfg(test)]
mod tests;

/// The document that `mxv sweep` prints.
pub(crate) const SWEEP: Document<Listing<SweepRow>> = Document::new(
    "mxv",
    "sweep",
    1,
    "Each live workspace that the run considered, whether it archived the workspace, would archive it on a dry run, or kept it for the reason that the row gives, and the bytes that each archive freed.",
)
.when_empty("no live workspace exists");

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

impl ArchiveArgs {
    /// Returns the arguments with which `mxv sweep` archives the workspace
    /// `name` without a question, deleting its docker volumes and stopping
    /// its units.
    pub(crate) fn unattended(name: &str) -> Self {
        Self {
            workspace: Some(name.to_owned()),
            force: false,
            delete_volumes: true,
            dry_run: DryRun::default(),
            yes: Yes::default(),
            unattended: true,
            keeps_units: false,
        }
    }
}

impl SweepRow {
    /// Returns the row of `workspace` in `state`, whose directory took
    /// `bytes`, with no reason, warning or board mount.
    fn new(workspace: &Workspace, state: SweepState, bytes: u64) -> Self {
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
    fn kept(workspace: &Workspace, reason: String) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(workspace, SweepState::Kept, 0)
        }
    }

    /// Runs the update of each board mount of `workspace`, records each
    /// update in the row, and warns about each update that failed.
    fn update_board_mounts(&mut self, workspace: &Workspace) {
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
/// prints after its sweep.
pub(crate) struct Summary {
    /// The workspaces that the run archived, or would archive.
    archived: usize,
    /// The bytes that they took.
    freed: u64,
    /// Whether the run is a dry run.
    planned: bool,
    /// The name and bytes of each workspace that the run archived whole,
    /// which the note names. A dry run
    /// and an archive that failed after it deleted the directory add none.
    restorable: Vec<(String, u64)>,
}

impl Summary {
    /// Returns the note's lines: one for each workspace in `restorable`,
    /// then the total. Each line names the command that brings the workspace
    /// back when `named`, as `mxv new` prints it, whose document has no place
    /// for a next step.
    fn lines(&self, named: bool) -> Vec<String> {
        let mut lines: Vec<String> = self
            .restorable
            .iter()
            .map(|(name, bytes)| {
                let back = if named {
                    let restore = calls::ticked(&calls::restore(name));
                    format!("; {restore} brings it back")
                } else {
                    String::new()
                };
                format!(
                    "mxv archived the workspace {name} and freed {}{back}.",
                    Size(*bytes)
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
        let workspaces = if self.archived == 1 {
            "1 workspace".to_owned()
        } else {
            format!("{} workspaces", self.archived)
        };
        format!("mxv {verb} {workspaces} and {noun} {}.", Size(self.freed))
    }
}

/// The most rows of a sweep that have a next step each.
const MOST_STEPS: usize = 10;

/// Returns the next steps of a sweep that printed `rows`: the command that
/// finishes each archive that failed after it deleted the directory, and then
/// the command that brings each other archived workspace back, at most
/// [`MOST_STEPS`] in all. When more rows need one, the last step lists the
/// archives.
fn steps(rows: &[SweepRow]) -> Vec<Next> {
    let archived = |failed: bool| {
        rows.iter()
            .filter(move |row| row.state == SweepState::Archived && row.reason.is_some() == failed)
    };
    let finish = archived(true).map(|row| {
        let about = format!(
            "The archive of {} deleted the workspace's directory and then failed, and the command finishes it",
            row.name
        );
        Next::new(about, Recovery::Run(calls::archive(&row.name)))
    });
    let back = archived(false).map(|row| {
        let about = format!(
            "The workspace {} is archived, and the command brings it back",
            row.name
        );
        Next::new(about, Recovery::Run(calls::restore(&row.name)))
    });
    let all: Vec<Next> = finish.chain(back).collect();
    let more = all.len() > MOST_STEPS;
    let list = Next::new(
        "List every archive, those of this sweep that have no step here included",
        Recovery::Run(Call::new(&["list"]).flag("archived")),
    );
    all.into_iter()
        .take(MOST_STEPS)
        .chain(more.then_some(list))
        .collect()
}

/// Runs `mxv new`, which archives the merged workspaces first unless
/// `--no-sweep` or a dry run says otherwise, and prints its result.
pub(crate) fn new(
    output: Run,
    environment: &Environment,
    args: &NewArgs,
    caller: &Caller,
) -> ExitCode {
    proxy::serving(
        output,
        |output, served| {
            if !args.no_sweep && !output.is_dry_run() {
                match before_new(output, environment, &args.name, served) {
                    Ok(Some(summary)) => crate::say(&summary.lines(true)),
                    Ok(None) => {}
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
    let verdicts = verdicts(environment, None, None)?;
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
    let listing = Listing::from_all(rows, None).note(crumbkit::Lines::new(summary.lines(false)));
    Ok(next::with(listing, steps))
}

/// Archives each merged workspace without a question, as `mxv new` does
/// before it makes a workspace, and returns the note that names each
/// workspace that it archived and what it freed, or `None` when it archived
/// nothing. It keeps the workspace
/// `named`, the name that `mxv new` was given, so that `mxv new` refuses a
/// name that a workspace holds as it does without the sweep.
pub(crate) fn before_new(
    output: &mut Run,
    environment: &Environment,
    named: &str,
    served: &mut Served,
) -> Result<Option<Summary>, crumbkit::Error> {
    let verdicts = verdicts(environment, Some(BEFORE_NEW_BUDGET), Some(named))?;
    let (rows, summary) = archive_merged(output, environment, verdicts, false, served)?;
    let archived = rows.iter().any(|row| row.state == SweepState::Archived);
    Ok(archived.then_some(summary))
}

/// The time after which the sweep before `mxv new` starts no new decision.
/// A decision that has started runs to the end, within the deadlines of its
/// fetch and its `gh` call. A workspace that the sweep reaches after this
/// time stays, and `mxv sweep` decides it later.
const BEFORE_NEW_BUDGET: Duration = Duration::from_secs(45);

/// Returns whether the change of `workspace` has merged, as `mxv sweep`
/// decides it, with the fetch and `gh` deadlines of
/// [`Workspaces::merge_verdict`]. A workspace that mxv cannot read is kept,
/// and the verdict says why.
pub(crate) fn verdict(
    workspaces: &multiverse::Workspaces<multiverse::Git>,
    github: &GitHub,
    workspace: &Workspace,
) -> Verdict {
    workspaces
        .merge_verdict(workspace, github)
        .unwrap_or_else(|error| Verdict::Kept(format!("mxv could not read it: {error}")))
}

/// Returns each live workspace with whether its change has merged. It
/// starts no new decision once `budget` has passed, and it keeps the
/// workspace `named` without deciding it.
fn verdicts(
    environment: &Environment,
    budget: Option<Duration>,
    named: Option<&str>,
) -> Result<Vec<(Workspace, Verdict)>, crumbkit::Error> {
    let started = clock::now();
    let workspaces = configured(environment)?;
    let records = workspaces.list().map_err(MxvFailure::from)?;
    let github = GitHub::on_path(environment.caller().path_dirs());
    let mut found = Vec::new();
    for workspace in records
        .workspaces
        .into_iter()
        .filter(|workspace| workspace.state() == WorkspaceState::Live)
    {
        if named == Some(workspace.name.as_str()) {
            found.push((workspace, Verdict::Kept("`mxv new` names it".to_owned())));
            continue;
        }
        if budget.is_some_and(|budget| started.elapsed() > budget) {
            found.push((
                workspace,
                Verdict::Kept("mxv ran out of time to check it".to_owned()),
            ));
            continue;
        }
        let verdict = verdict(&workspaces, &github, &workspace);
        found.push((workspace, verdict));
    }
    Ok(found)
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
            Verdict::Kept(reason) => {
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
    let mut row = match archive::archive(output, environment, args, served) {
        Ok(result) => {
            let result = result.value();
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
