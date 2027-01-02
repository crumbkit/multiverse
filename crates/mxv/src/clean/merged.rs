//! `mxv clean merged`, which archives live workspaces whose branch has
//! merged (and updates their board mounts), plus the shared single-workspace
//! archive helper used by `mxv clean all` and `mxv reclaim --need disk`.

use crumbkit::{Batch, DryRun, Run, Yes};
use multiverse::{
    ArchivePlanned, Git, GitHub, MergeTips, Mode, Verdict, Workspace, WorkspaceState, Workspaces,
    each_in_quotes, in_quotes, update_board_mount,
};

use super::row::{CleanRow, CleanState, workspaces_text};
use crate::archive::failure::{Asked, Given};
use crate::archive::{self, ArchiveArgs, Ended};
use crate::calls;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::question::ending::{a_yes, declared_paths};
use crate::rows::joined;
use crate::together::together;
use crate::units::Size;
use crate::verbs::configured;

/// How many workspaces mxv checks for merged status at the same time.
const MOST_AT_ONCE: usize = 4;

/// Whether mxv archives a workspace because its change has merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    /// The change has merged. The tips were read before the check began.
    Merged(MergeTips),
    /// The workspace stays, for the reason in a sentence.
    Kept(String),
    /// The workspace stays, because a step of the check failed.
    Unchecked(String),
}

/// What [`archive_one`] did with one workspace.
pub(super) struct ArchivedOne {
    /// Whether the workspace was archived, already archived, or kept.
    pub(super) state: ArchivedState,
    /// Bytes freed (0 when kept or already archived).
    pub(super) freed: Size,
    /// Reason when kept, or error after deleting the directory.
    pub(super) reason: Option<String>,
    /// Warnings from the archive or failed board-mount updates.
    pub(super) warnings: Vec<String>,
}

/// Outcome state of [`archive_one`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArchivedState {
    /// The run archived the workspace.
    Archived,
    /// An earlier run had archived the workspace already.
    AlreadyArchived,
    /// The run kept the workspace.
    Kept,
}

impl ArchiveArgs {
    /// Returns the arguments with which `mxv clean merged` archives `name`
    /// without a question of its own, stopping its units.
    pub(crate) fn unattended(name: &str) -> Self {
        Self {
            name: None,
            workspace: Some(name.to_owned()),
            force: false,
            dry_run: DryRun::default(),
            yes: Yes::default(),
            unattended: true,
            keeps_units: false,
        }
    }
}

/// Outcome of checking at plan time whether a merged workspace can be
/// archived.
pub(super) enum PlannedArchive {
    /// Ready to archive; carries any paths that only a repository's own
    /// `mxv.toml` declares disposable, which archiving will delete.
    Ready { manifest: Vec<String> },
    /// An earlier run archived this workspace already.
    AlreadyArchived,
    /// Archiving is refused at plan time (for example an outside process in
    /// the workspace, a taken archive name, or an unkeepable file).
    Refused(String),
}

/// Checks at plan time whether archiving `workspace` would proceed or refuse,
/// without taking a lock or modifying anything.
pub(super) fn plan_archive(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    workspace: &Workspace,
) -> PlannedArchive {
    let name = &workspace.name;
    let args = ArchiveArgs::unattended(name.as_str());
    let given = Given::archive(&args, true);
    let planned = (|| -> Result<ArchivePlanned, crumbkit::Error> {
        let records = archive::archives(environment)?;
        let options = archive::options(environment, name, &args)?;
        let planned = workspaces
            .plan_archive(&records, name, options, Mode::DryRun)
            .map_err(MxvFailure::from)?;
        if matches!(planned, ArchivePlanned::Ready(_)) {
            let running = processes::running(environment, workspace)?;
            if running.is_empty() {
                archive::refuse_outsider(workspace, given)?;
            }
        }
        Ok(planned)
    })();
    match planned {
        Ok(ArchivePlanned::Ready(plan)) => PlannedArchive::Ready {
            manifest: plan.removal.manifest,
        },
        Ok(ArchivePlanned::Unchanged(_)) => PlannedArchive::AlreadyArchived,
        Ok(ArchivePlanned::Refused(refusal)) => PlannedArchive::Refused(
            Asked::new(environment, name, given)
                .refused(refusal)
                .to_string(),
        ),
        Err(error) => PlannedArchive::Refused(error.to_string()),
    }
}

/// Returns `(sentence, clause, asks)` for archiving `merged`, where each
/// entry is `(workspace_name, manifest_declared_paths)`.
pub(super) fn merged_details(merged: &[(&str, &[String])]) -> (String, String, &'static str) {
    let names: Vec<&str> = merged.iter().map(|(name, _)| *name).collect();
    let (whose, asks) = match names.as_slice() {
        [one] => (format!("the merged workspace {one}"), "Archive it?"),
        many => (
            format!("the merged workspaces {}", many.join(", ")),
            "Archive them?",
        ),
    };
    let declared: Vec<String> = merged
        .iter()
        .flat_map(|(name, paths)| {
            paths
                .iter()
                .map(move |path| format!("{} in {name}", in_quotes(path)))
        })
        .collect();
    let mut sentence = format!("Archive {whose}? (Gitignored files are not archived.)");
    if !declared.is_empty() {
        sentence.push_str(&format!(
            " This deletes {}, which only the repository's mxv.toml declares disposable.",
            declared.join(", ")
        ));
    }
    let count: usize = merged.iter().map(|(_, paths)| paths.len()).sum();
    let paths =
        declared_paths(count).map_or_else(String::new, |paths| format!(" and deletes {paths}"));
    let clause = format!("archives {whose}{paths}");
    (sentence, clause, asks)
}

/// Returns the confirmation question for archiving `merged` workspaces.
pub(super) fn merged_question(merged: &[(&str, &[String])]) -> String {
    let (sentence, clause, asks) = merged_details(merged);
    [sentence, a_yes(&[clause], asks)].join("\n")
}

/// Evaluates merge verdicts for `live` workspaces.
pub(super) fn plan_verdicts_for(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    live: Vec<Workspace>,
) -> Vec<(Workspace, Decision)> {
    let github = GitHub::on_path(environment.caller().path_dirs());
    together(live, MOST_AT_ONCE, |workspace| {
        let decision = verdict(workspaces, &github, &workspace);
        (workspace, decision)
    })
}

/// Evaluates merge verdicts for all live workspaces in `workspaces`.
pub(super) fn plan_verdicts(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
) -> Result<Vec<(Workspace, Decision)>, crumbkit::Error> {
    let records = workspaces.list().map_err(MxvFailure::from)?;
    let live: Vec<Workspace> = records
        .workspaces
        .into_iter()
        .filter(|workspace| workspace.state() == WorkspaceState::Live)
        .collect();
    Ok(plan_verdicts_for(environment, workspaces, live))
}

/// Archives one merged `workspace` (or plans it on a dry run), returning its
/// row and, when newly archived cleanly, `(name, freed_bytes)` for the restore
/// hint.
pub(super) fn archive_merged(
    output: &mut Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    workspace: &Workspace,
    tips: &MergeTips,
    planned: bool,
    served: &mut Served,
) -> (CleanRow, Option<(String, u64)>) {
    let name = workspace.name.to_string();
    let bytes = workspaces
        .disk_usage(workspace)
        .map_or(0, |usage| usage.bytes);
    if planned {
        return (
            CleanRow::plain(name, CleanState::WouldArchive, bytes, None),
            None,
        );
    }
    let args = ArchiveArgs::unattended(&name);
    match archive_one(
        output,
        environment,
        workspace,
        bytes,
        &args,
        Some(tips),
        served,
    ) {
        Ok(done) => {
            let mut restorable = None;
            let state = match done.state {
                ArchivedState::Archived => {
                    if done.reason.is_none() {
                        restorable = Some((name.clone(), done.freed.0));
                    }
                    CleanState::Archived
                }
                ArchivedState::AlreadyArchived | ArchivedState::Kept => CleanState::Kept,
            };
            let reason = match done.state {
                ArchivedState::AlreadyArchived => {
                    Some("an earlier run archived it already".to_owned())
                }
                ArchivedState::Archived | ArchivedState::Kept => done.reason,
            };
            let mut row = CleanRow::plain(name, state, done.freed.0, reason);
            row.warnings = joined(&done.warnings);
            (row, restorable)
        }
        Err(error) => (
            CleanRow::plain(
                name,
                CleanState::Kept,
                0,
                Some(format!("the archive failed: {error}")),
            ),
            None,
        ),
    }
}

/// Planned action for one workspace in `mxv clean merged`.
enum MergedItem {
    /// Merged and ready to archive.
    Ready {
        workspace: Box<Workspace>,
        tips: MergeTips,
        manifest: Vec<String>,
    },
    /// Kept, with the reason for its row.
    Kept { name: String, reason: String },
}

/// Archives merged live workspaces, or lists them on a dry run, returning a
/// batch of [`CleanRow`]s for `mxv clean merged`.
pub(super) fn run(
    output: &mut Run,
    environment: &Environment,
    yes: Yes,
    served: &mut Served,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    let planned = output.is_dry_run();
    let workspaces = configured(environment)?;
    let items: Vec<MergedItem> = plan_verdicts(environment, &workspaces)?
        .into_iter()
        .map(|(workspace, decision)| match decision {
            Decision::Merged(tips) => match plan_archive(environment, &workspaces, &workspace) {
                PlannedArchive::Ready { manifest } => MergedItem::Ready {
                    workspace: Box::new(workspace),
                    tips,
                    manifest,
                },
                PlannedArchive::AlreadyArchived => MergedItem::Kept {
                    name: workspace.name.to_string(),
                    reason: "an earlier run archived it already".to_owned(),
                },
                PlannedArchive::Refused(reason) => MergedItem::Kept {
                    name: workspace.name.to_string(),
                    reason,
                },
            },
            Decision::Kept(reason) | Decision::Unchecked(reason) => MergedItem::Kept {
                name: workspace.name.to_string(),
                reason,
            },
        })
        .collect();
    let ready: Vec<(&str, &[String])> = items
        .iter()
        .filter_map(|item| match item {
            MergedItem::Ready {
                workspace,
                manifest,
                ..
            } => Some((workspace.name.as_str(), manifest.as_slice())),
            MergedItem::Kept { .. } => None,
        })
        .collect();
    if !planned && !ready.is_empty() {
        crate::question::confirm(output, yes, &merged_question(&ready))?;
    }
    let mut keys = Vec::with_capacity(items.len());
    let mut rows = Vec::with_capacity(items.len());
    let mut archived = 0_usize;
    let mut freed = 0_u64;
    let mut restorable: Vec<(String, u64)> = Vec::new();
    for item in items {
        match item {
            MergedItem::Kept { name, reason } => {
                keys.push(name.clone());
                rows.push(Ok(CleanRow::plain(name, CleanState::Kept, 0, Some(reason))));
            }
            MergedItem::Ready {
                workspace,
                tips,
                manifest,
            } => {
                keys.push(workspace.name.to_string());
                let (mut row, restore) = archive_merged(
                    output,
                    environment,
                    &workspaces,
                    &workspace,
                    &tips,
                    planned,
                    served,
                );
                if planned {
                    row.manifest_paths = manifest;
                }
                if matches!(row.state, CleanState::Archived | CleanState::WouldArchive) {
                    archived += 1;
                    freed = freed.saturating_add(row.freed.0);
                }
                restorable.extend(restore);
                rows.push(Ok(row));
            }
        }
    }
    let mut batch = Batch::new(&keys);
    for row in rows {
        batch.push(row);
    }
    let mut lines = restorable_lines(&restorable);
    let (verb, noun) = if planned {
        ("would archive", "would free")
    } else {
        ("archived", "freed")
    };
    lines.push(format!(
        "mxv {verb} {} and {noun} {}.",
        workspaces_text(archived),
        Size(freed)
    ));
    Ok(batch.note(crumbkit::Lines::new(lines)))
}

/// Returns the restore-hint lines for each newly archived workspace.
pub(super) fn restorable_lines(restorable: &[(String, u64)]) -> Vec<String> {
    restorable
        .iter()
        .map(|(name, bytes)| {
            format!(
                "mxv archived the workspace {name} and freed {}; {} brings it back.",
                Size(*bytes),
                calls::ticked(&calls::restore(name))
            )
        })
        .collect()
}

/// Returns whether the change of `workspace` has merged.
fn verdict(workspaces: &Workspaces<Git>, github: &GitHub, workspace: &Workspace) -> Decision {
    workspaces
        .merge_tips(workspace)
        .and_then(|tips| {
            let verdict = workspaces.merge_verdict(workspace, &tips, github)?;
            Ok(match verdict {
                Verdict::Merged => Decision::Merged(tips),
                Verdict::Kept(reason) => Decision::Kept(reason),
                Verdict::Unchecked(reason) => Decision::Unchecked(reason),
            })
        })
        .unwrap_or_else(|error| Decision::Unchecked(format!("mxv could not read it: {error}")))
}

/// Archives `workspace`, whose directory takes `bytes`, with `args`, then
/// updates its board mounts, and returns the outcome.
pub(super) fn archive_one(
    output: &mut Run,
    environment: &Environment,
    workspace: &Workspace,
    bytes: u64,
    args: &ArchiveArgs,
    tips: Option<&MergeTips>,
    served: &mut Served,
) -> Result<ArchivedOne, crumbkit::Error> {
    let name = workspace.name.as_str();
    let (state, freed, reason, uncommitted, mut warnings) =
        match archive::archive_while_merged(output, environment, args, tips, served) {
            Ok(Ended::Kept(reason)) => {
                return Ok(ArchivedOne {
                    state: ArchivedState::Kept,
                    freed: Size(0),
                    reason: Some(reason),
                    warnings: Vec::new(),
                });
            }
            Ok(Ended::Done(result)) => {
                let result = result.value();
                if result.already_archived() {
                    return Ok(ArchivedOne {
                        state: ArchivedState::AlreadyArchived,
                        freed: Size(0),
                        reason: None,
                        warnings: Vec::new(),
                    });
                }
                (
                    ArchivedState::Archived,
                    Size(bytes),
                    None,
                    result.uncommitted_folders(),
                    result.warnings().to_vec(),
                )
            }
            Err(error) if workspace.path.exists() => return Err(error),
            Err(error) => (
                ArchivedState::Archived,
                Size(bytes),
                Some(format!(
                    "the archive deleted the directory and then failed: {error}; {} finishes it",
                    calls::ticked(&calls::archive(name))
                )),
                Vec::new(),
                Vec::new(),
            ),
        };
    let mut notes: Vec<String> = warnings
        .iter()
        .map(|warning| format!("{name}: {warning}"))
        .collect();
    notes.extend(reason.clone().map(|reason| format!("{name}: {reason}")));
    if !uncommitted.is_empty() {
        notes.push(format!(
            "the archive of {name} kept uncommitted work of {} as work-in-progress commits; {} puts it back",
            each_in_quotes(&uncommitted, ", "),
            calls::ticked(&calls::restore(name))
        ));
    }
    crate::warn(&notes);
    let mut mount_failures = Vec::new();
    for mount in &workspace.board_mounts {
        let text = format!(
            "{} in {}",
            in_quotes(&mount.path),
            in_quotes(&mount.board.display())
        );
        if let Err(why) = update_board_mount(mount) {
            mount_failures.push(format!("{text}: {why}; run {} to retry", retry(mount)));
        }
    }
    crate::warn(&mount_failures);
    warnings.extend(mount_failures);
    Ok(ArchivedOne {
        state,
        freed,
        reason,
        warnings,
    })
}

/// Returns the command that runs the update of `mount` again, between
/// backticks, or its name alone when the board or the mount cannot print.
pub(crate) fn retry(mount: &multiverse::BoardMount) -> String {
    let words: [&dyn crate::command::Word; 5] =
        [&"-C", &mount.board, &"mount", &"update", &mount.path];
    crate::command::pasted(crate::command::line("board", &words), "board mount update")
}
