//! The verb `clean`, with subcommands `all`, `disposable`, `merged`, and
//! `orphans`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crumbkit::{Batch, Document, Run};
use multiverse::in_quotes;

use crate::caller::Caller;
use crate::calls;
use crate::cli::{CleanAllArgs, CleanCommand};
use crate::environment::Environment;
use crate::proxy::Served;
use crate::question::ending::{a_yes, declared_paths};
use crate::units::Size;

mod archiving;
mod candidate;
mod measuring;
mod merged;
mod orphans;
mod passes;
mod repair;
mod row;
mod selected;
#[cfg(test)]
mod tests;

use candidate::Candidate;
pub(crate) use candidate::Holder;
#[cfg(test)]
pub(crate) use merged::retry;
pub(crate) use row::{CleanRow, CleanState};
use row::{from_manifest, workspaces_text};
pub(crate) use selected::record_name;

/// The idle age when neither `--idle` nor the config file's `clean_idle`
/// sets one: seven days.
pub(crate) const DEFAULT_IDLE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The document that `mxv clean all` prints.
pub(crate) const CLEAN_ALL: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean-all",
    1,
    "Each workspace or derived-orphan failure that the run considered, with what it cleaned or archived, or would on a dry run, and the bytes that this freed, or why it kept the workspace.",
);

/// The document that `mxv clean disposable` prints.
pub(crate) const CLEAN_DISPOSABLE: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean-disposable",
    1,
    "Each workspace that the run considered, with the disposable directories it deleted, or would delete on a dry run, and the bytes that this freed, or why it kept the workspace.",
);

/// The document that `mxv clean merged` prints.
pub(crate) const CLEAN_MERGED: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean-merged",
    1,
    "Each live workspace that the run considered, whether it archived the workspace, would archive it on a dry run, or kept it for the reason that the row gives, and the bytes that this freed.",
);

/// The document that `mxv clean orphans` prints.
pub(crate) const CLEAN_ORPHANS: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean-orphans",
    1,
    "Each orphaned item that the run found, whether it deleted it, would delete it on a dry run, or kept it for the reason that the row gives, and the bytes that this freed.",
);

/// Returns the document definition for `command`.
pub(crate) const fn document(command: &CleanCommand) -> Document<Batch<CleanRow, crumbkit::Error>> {
    match command {
        CleanCommand::All(_) => CLEAN_ALL,
        CleanCommand::Disposable(_) => CLEAN_DISPOSABLE,
        CleanCommand::Merged(_) => CLEAN_MERGED,
        CleanCommand::Orphans(_) => CLEAN_ORPHANS,
    }
}

/// Returns the question line and `a_yes` clause for deleting disposable
/// directories of `picked`.
fn disposable_details(picked: &[&Candidate]) -> (String, String) {
    let declared: Vec<String> = picked
        .iter()
        .flat_map(|candidate| {
            from_manifest(&candidate.paths)
                .into_iter()
                .map(|path| format!("{} in {}", in_quotes(&path), candidate.workspace.name))
        })
        .collect();
    let whose = match picked {
        [one] => format!("the workspace {}", one.workspace.name),
        many => workspaces_text(many.len()),
    };
    let named = match picked {
        [one] => format!("the workspace {}", one.workspace.name),
        many => {
            let names: Vec<&str> = many
                .iter()
                .map(|candidate| candidate.workspace.name.as_str())
                .collect();
            format!("{} ({})", workspaces_text(many.len()), names.join(", "))
        }
    };
    let mut line = format!("Delete the disposable directories of {named}?");
    if !declared.is_empty() {
        line.push_str(&format!(
            " This deletes {}, which only the repository's mxv.toml declares disposable.",
            declared.join(", ")
        ));
    }
    let count: usize = picked
        .iter()
        .map(|candidate| from_manifest(&candidate.paths).len())
        .sum();
    let paths =
        declared_paths(count).map_or_else(String::new, |paths| format!(", including {paths}"));
    let clause = format!("deletes the disposable directories of {whose}{paths}");
    (line, clause)
}

/// Returns the question that `mxv clean disposable` asks before deleting
/// disposable directories of `picked`.
fn disposable_question(picked: &[&Candidate]) -> String {
    let (line, clause) = disposable_details(picked);
    [line, a_yes(&[clause], "Delete them?")].join("\n")
}

/// Returns the combined question that `mxv clean all` asks when sweeping
/// derived orphans, cleaning disposable directories, and/or archiving merged
/// workspaces.
fn all_question(
    derived: &repair::DerivedOrphans,
    picked: &[&Candidate],
    merged: &[(&str, &[String])],
) -> String {
    if derived.is_empty() && merged.is_empty() {
        return disposable_question(picked);
    }
    if derived.is_empty() && picked.is_empty() {
        return merged::merged_question(merged);
    }
    if picked.is_empty() && merged.is_empty() {
        let line = derived.question_line().unwrap_or_default();
        let (clause, asks) = derived
            .yes_clause()
            .unwrap_or_else(|| (String::new(), "Delete them?"));
        return [line, a_yes(&[clause], asks)].join("\n");
    }
    let mut lines = Vec::new();
    let mut clauses = Vec::new();
    if let (Some(line), Some((clause, _))) = (derived.question_line(), derived.yes_clause()) {
        lines.push(line);
        clauses.push(clause);
    }
    if !picked.is_empty() {
        let (line, clause) = disposable_details(picked);
        lines.push(line);
        clauses.push(clause);
    }
    if !merged.is_empty() {
        let (line, clause, _) = merged::merged_details(merged);
        lines.push(line);
        clauses.push(clause);
    }
    lines.push(a_yes(&clauses, "Proceed?"));
    lines.join("\n")
}

/// What a run of [`run`] cleans, and how it asks.
pub(crate) struct Selection<'a> {
    /// The names of the workspaces to clean, or none for every workspace.
    pub(crate) names: &'a [String],
    /// Bytes to free (for `mxv reclaim --need disk`), or `None` to clean all
    /// idle selected workspaces.
    pub(crate) need: Option<u64>,
    /// The idle age, or `None` for the config file's `clean_idle`, or else
    /// [`DEFAULT_IDLE`].
    pub(crate) idle: Option<Duration>,
    /// Keeps paths that only a repository's own `mxv.toml` declares disposable
    /// when no person confirms them.
    pub(crate) hold: Option<Holder>,
    /// The `--yes` that answers the question before deleting, or `None` when
    /// the caller asks no question.
    pub(crate) ask: Option<crumbkit::Yes>,
    /// Whether to sweep derived-state orphans first (used by `clean all` and
    /// `reclaim --need disk`).
    pub(crate) derived_orphans: bool,
    /// Whether to archive workspaces idle longer than `archive_idle` (used by
    /// `reclaim --need disk`).
    pub(crate) archive_idle: bool,
}

/// What a run of [`run`] did with each workspace it considered.
pub(crate) struct Cleaned {
    /// The key of each row or failure, in the order of `results`.
    pub(crate) keys: Vec<String>,
    /// The row or the failure of each workspace.
    pub(crate) results: Vec<Result<CleanRow, crumbkit::Error>>,
    /// The bytes that the run freed, or would free on a dry run.
    pub(crate) freed: u64,
    /// What the run prints after its rows.
    summary: String,
}

/// Runs `mxv clean` in the selected subcommand (`all`, `disposable`, `merged`,
/// or `orphans`).
pub(crate) fn clean(
    output: &mut Run,
    environment: &Environment,
    command: &CleanCommand,
    caller: &Caller,
    served: &mut Served,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    match command {
        CleanCommand::All(args) => run_all(output, environment, args, caller, served),
        CleanCommand::Disposable(args) => {
            let cleaned = run(
                output,
                environment,
                &Selection {
                    names: &args.names,
                    need: None,
                    idle: args.idle,
                    // `Yes` hides its flag, and only its default holds no `--yes`.
                    hold: (args.yes != crumbkit::Yes::default() && !args.disposable)
                        .then_some(Holder(args.idle)),
                    ask: Some(args.yes),
                    derived_orphans: false,
                    archive_idle: false,
                },
                served,
            )?;
            let mut batch = Batch::new(&cleaned.keys);
            for result in cleaned.results {
                batch.push(caller.told(result));
            }
            Ok(batch.note(crate::question::lines(&cleaned.summary)))
        }
        CleanCommand::Merged(args) => merged::run(output, environment, args.yes, served),
        CleanCommand::Orphans(args) => {
            orphans::run(output, environment, args.delete_aside, args.yes, caller)
        }
    }
}

/// Planned merged-workspace outcomes for [`run_all`].
struct PlannedMerged {
    /// Merged workspaces ready to archive, with their merge tips and
    /// manifest-declared disposable paths.
    ready: Vec<(multiverse::Workspace, multiverse::MergeTips, Vec<String>)>,
    /// Merged workspaces already archived on disk.
    already: Vec<String>,
    /// Merged workspaces kept from archiving (either refused at plan time or
    /// held back under `--yes` without `--disposable`), with their reason.
    refused: BTreeMap<String, String>,
    /// Names of workspaces handled by the merged pass (`ready` + `already`).
    handled: BTreeSet<String>,
}

/// Evaluates merge verdicts and plan-time archive checks for `mxv clean all`.
fn plan_merged_for_all(
    environment: &Environment,
    passes: &passes::Passes,
    hold: Option<Holder>,
) -> PlannedMerged {
    let live_unpinned = passes.live_unpinned_workspaces();
    let verdicts = merged::plan_verdicts_for(environment, &passes.workspaces, live_unpinned);
    let mut planned = PlannedMerged {
        ready: Vec::new(),
        already: Vec::new(),
        refused: BTreeMap::new(),
        handled: BTreeSet::new(),
    };
    for (workspace, decision) in verdicts {
        let merged::Decision::Merged(tips) = decision else {
            continue;
        };
        let name = workspace.name.to_string();
        match merged::plan_archive(environment, &passes.workspaces, &workspace) {
            merged::PlannedArchive::Ready { manifest } => {
                if hold.is_some() && !manifest.is_empty() {
                    let paths = declared_paths(manifest.len()).unwrap_or_default();
                    let archive = calls::archive(workspace.name.as_str());
                    planned.refused.insert(
                        name,
                        format!(
                            "its branch merged, but archiving would delete {paths}; {} says what goes; {}",
                            calls::ticked(&calls::dry_run(archive.clone())),
                            calls::left_to_person(&archive, "those paths")
                        ),
                    );
                } else {
                    planned.handled.insert(name);
                    planned.ready.push((workspace, tips, manifest));
                }
            }
            merged::PlannedArchive::AlreadyArchived => {
                planned.handled.insert(name.clone());
                planned.already.push(name);
            }
            merged::PlannedArchive::Refused(reason) => {
                planned.refused.insert(name, reason);
            }
        }
    }
    planned
}

/// Rows and restore hints produced by [`execute_merged_for_all`].
struct MergedExecuted {
    /// Per-workspace rows for merged workspaces.
    rows: Vec<(String, Result<CleanRow, crumbkit::Error>)>,
    /// `(name, bytes)` restore hints for newly archived workspaces.
    restorable: Vec<(String, u64)>,
}

/// Archives (or dry-run plans) the merged workspaces in `merged`, returning
/// their rows and restore hints.
fn execute_merged_for_all(
    output: &mut Run,
    environment: &Environment,
    passes: &passes::Passes,
    merged: &PlannedMerged,
    planned: bool,
    served: &mut Served,
) -> MergedExecuted {
    let mut rows = Vec::new();
    let mut restorable = Vec::new();
    let measured_at = passes.measured_at();
    for (workspace, tips, manifest) in &merged.ready {
        let key = workspace.name.to_string();
        let (mut row, restore) = if planned {
            let row = passes.candidate_for(&key).map_or_else(
                || {
                    let bytes = passes
                        .workspaces
                        .disk_usage(workspace)
                        .map_or(0, |usage| usage.bytes);
                    CleanRow::plain(key.clone(), CleanState::WouldArchive, bytes, None)
                },
                |candidate| {
                    let mut row = candidate.row(CleanState::WouldArchive, None, measured_at);
                    row.freed = Size(candidate.bytes);
                    row
                },
            );
            (row, None)
        } else {
            merged::archive_merged(
                output,
                environment,
                &passes.workspaces,
                workspace,
                tips,
                false,
                served,
            )
        };
        if planned {
            row.manifest_paths.clone_from(manifest);
        }
        restorable.extend(restore);
        rows.push((key, Ok(row)));
    }
    for key in &merged.already {
        rows.push((
            key.clone(),
            Ok(CleanRow::plain(
                key.clone(),
                CleanState::Kept,
                0,
                Some("an earlier run archived it already".to_owned()),
            )),
        ));
    }
    MergedExecuted { rows, restorable }
}

/// Runs all three safe cleanup passes for `mxv clean all`: derived-state
/// orphans, merged workspaces, and disposable directories of remaining idle
/// workspaces.
fn run_all(
    output: &mut Run,
    environment: &Environment,
    args: &CleanAllArgs,
    caller: &Caller,
    served: &mut Served,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    let planned = output.is_dry_run();
    let hold =
        (args.yes != crumbkit::Yes::default() && !args.disposable).then_some(Holder(args.idle));
    let passes = passes::plan(
        environment,
        &Selection {
            names: &[],
            need: None,
            idle: args.idle,
            hold,
            ask: None,
            derived_orphans: true,
            archive_idle: false,
        },
    )?;
    let mut merged = plan_merged_for_all(environment, &passes, hold);
    let picked: Vec<&Candidate> = passes
        .picked_candidates()
        .into_iter()
        .filter(|candidate| !merged.handled.contains(candidate.workspace.name.as_str()))
        .collect();
    let merged_prompt: Vec<(&str, &[String])> = merged
        .ready
        .iter()
        .map(|(workspace, _, manifest)| (workspace.name.as_str(), manifest.as_slice()))
        .collect();
    if !planned && (!passes.derived.is_empty() || !picked.is_empty() || !merged.ready.is_empty()) {
        crate::question::confirm(
            output,
            args.yes,
            &all_question(&passes.derived, &picked, &merged_prompt),
        )?;
    }
    let derived_swept = repair::run(environment, &passes.workspaces, &passes.derived, planned);
    let mut ordered: Vec<(String, Result<CleanRow, crumbkit::Error>)> = derived_swept
        .rows
        .into_iter()
        .map(|(key, result)| (key, caller.told(result)))
        .collect();
    let derived = derived_swept.freed;
    let MergedExecuted {
        rows: mut workspace_rows,
        restorable,
    } = execute_merged_for_all(output, environment, &passes, &merged, planned, served);
    for (key, result) in passes.run_except(output, environment, planned, served, &merged.handled) {
        let result = match (result, merged.refused.remove(&key)) {
            (Ok(mut row), Some(refusal)) => {
                if row.state == CleanState::Kept || row.reason.is_none() {
                    row.reason = Some(refusal);
                }
                Ok(row)
            }
            (result, _) => result,
        };
        workspace_rows.push((key, caller.told(result)));
    }
    workspace_rows.sort_by_key(|(_, result)| rank(result));
    ordered.extend(workspace_rows);
    let mut tally = archiving::Tally::default();
    for (_, result) in &ordered {
        if let Ok(row) = result {
            tally.count(row);
        }
    }
    let mut lines = merged::restorable_lines(&restorable);
    lines.push(tally.summary(derived, planned));
    let (keys, results): (Vec<_>, Vec<_>) = ordered.into_iter().unzip();
    let mut batch = Batch::new(&keys);
    for result in results {
        batch.push(result);
    }
    Ok(batch.note(crumbkit::Lines::new(lines)))
}

/// Runs the passes that `plan` selects, or reports what they would do on a
/// dry run, and returns what the run did with each workspace it considered.
pub(crate) fn run(
    output: &mut Run,
    environment: &Environment,
    plan: &Selection<'_>,
    served: &mut Served,
) -> Result<Cleaned, crumbkit::Error> {
    let planned = output.is_dry_run();
    let passes = passes::plan(environment, plan)?;
    if !planned && let Some(yes) = plan.ask {
        let picked = passes.picked_candidates();
        if !picked.is_empty() {
            crate::question::confirm(output, yes, &disposable_question(&picked))?;
        }
    }
    let derived_swept = repair::run(environment, &passes.workspaces, &passes.derived, planned);
    let mut ordered = derived_swept.rows;
    let derived = derived_swept.freed;
    let mut results = passes.run(output, environment, planned, served);
    results.sort_by_key(|(_, result)| rank(result));
    ordered.extend(results);
    let mut freed = derived;
    let mut tally = archiving::Tally::default();
    for (_, result) in &ordered {
        if let Ok(row) = result {
            freed = freed.saturating_add(row.freed.0);
            tally.count(row);
        }
    }
    let summary = tally.summary(derived, planned);
    let (keys, results) = ordered.into_iter().unzip();
    Ok(Cleaned {
        keys,
        results,
        freed,
        summary,
    })
}

/// Returns where a row of `result` goes in the output: the cleaned
/// workspaces first, then the archived ones, then the kept ones and the
/// failures.
fn rank(result: &Result<CleanRow, crumbkit::Error>) -> u8 {
    match result {
        Ok(row) => match row.state {
            CleanState::Cleaned | CleanState::WouldClean => 1,
            CleanState::Archived
            | CleanState::WouldArchive
            | CleanState::Deleted
            | CleanState::WouldDelete => 2,
            CleanState::Kept => 3,
        },
        Err(_) => 3,
    }
}
