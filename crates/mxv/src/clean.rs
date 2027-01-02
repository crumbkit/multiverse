//! The verb `clean`, with subcommands `all`, `disposable`, `merged`, and
//! `orphans`.

use std::collections::BTreeSet;
use std::time::Duration;

use crumbkit::{Batch, Document, Run};
use multiverse::in_quotes;

use crate::caller::Caller;
use crate::cli::{CleanAllArgs, CleanCommand};
use crate::environment::Environment;
use crate::proxy::Served;
use crate::question::ending::{a_yes, declared_paths};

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

/// The document that `mxv clean` subcommands print.
pub(crate) const CLEAN: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean",
    4,
    "Each workspace or orphan item that the run considered, with what it cleaned, archived or deleted, or would on a dry run, and the bytes that this freed, or why it kept the item, and a failure for each item that could not be cleaned or deleted.",
);

/// Returns the optional manifest-declared sentence and `a_yes` clause for
/// deleting disposable directories of `picked`.
fn disposable_details(picked: &[&Candidate]) -> (Option<String>, String) {
    let declared: Vec<String> = picked
        .iter()
        .flat_map(|candidate| {
            from_manifest(&candidate.paths)
                .into_iter()
                .map(|path| format!("{} in {}", in_quotes(&path), candidate.workspace.name))
        })
        .collect();
    let sentence = (!declared.is_empty()).then(|| {
        format!(
            " This deletes {}, which only the repository's mxv.toml declares disposable.",
            declared.join(", ")
        )
    });
    let whose = match picked {
        [one] => format!("the workspace {}", one.workspace.name),
        many => workspaces_text(many.len()),
    };
    let count: usize = picked
        .iter()
        .map(|candidate| from_manifest(&candidate.paths).len())
        .sum();
    let paths =
        declared_paths(count).map_or_else(String::new, |paths| format!(", including {paths}"));
    let clause = format!("deletes the disposable directories of {whose}{paths}");
    (sentence, clause)
}

/// Returns the question that `mxv clean disposable` asks before deleting
/// disposable directories of `picked`.
fn disposable_question(picked: &[&Candidate]) -> String {
    let (sentence, clause) = disposable_details(picked);
    let mut line = format!(
        "Delete the disposable directories of {}?",
        workspaces_text(picked.len())
    );
    if let Some(sentence) = sentence {
        line.push_str(&sentence);
    }
    [line, a_yes(&[clause], "Delete them?")].join("\n")
}

/// Returns the combined question that `mxv clean all` asks when cleaning
/// disposable directories and/or archiving merged workspaces.
fn all_question(picked: &[&Candidate], merged: &[&str]) -> String {
    if merged.is_empty() {
        return disposable_question(picked);
    }
    if picked.is_empty() {
        return merged::merged_question(merged);
    }
    let (sentence, clause) = disposable_details(picked);
    let mut line = format!(
        "Delete the disposable directories of {} and archive the merged workspaces {}?",
        workspaces_text(picked.len()),
        merged.join(", ")
    );
    if let Some(sentence) = sentence {
        line.push_str(&sentence);
    }
    let clauses = [
        clause,
        format!("archives the merged workspaces {}", merged.join(", ")),
    ];
    [line, a_yes(&clauses, "Proceed?")].join("\n")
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
    let verdicts = merged::plan_verdicts(environment, &passes.workspaces)?;
    let merged_workspaces: Vec<_> = verdicts
        .into_iter()
        .filter_map(|(workspace, decision)| match decision {
            merged::Decision::Merged(tips) => Some((workspace, tips)),
            merged::Decision::Kept(_) | merged::Decision::Unchecked(_) => None,
        })
        .collect();
    let merged_set: BTreeSet<String> = merged_workspaces
        .iter()
        .map(|(workspace, _)| workspace.name.to_string())
        .collect();
    let picked: Vec<&Candidate> = passes
        .picked_candidates()
        .into_iter()
        .filter(|candidate| !merged_set.contains(candidate.workspace.name.as_str()))
        .collect();
    let merged_names: Vec<&str> = merged_workspaces
        .iter()
        .map(|(workspace, _)| workspace.name.as_str())
        .collect();
    if !planned && (!picked.is_empty() || !merged_names.is_empty()) {
        crate::question::confirm(output, args.yes, &all_question(&picked, &merged_names))?;
    }
    let derived_swept = repair::run(environment, &passes.workspaces, &passes.derived, planned);
    let mut ordered: Vec<(String, Result<CleanRow, crumbkit::Error>)> = derived_swept
        .rows
        .into_iter()
        .map(|(key, result)| (key, caller.told(result)))
        .collect();
    let derived = derived_swept.freed;
    let mut workspace_rows = Vec::new();
    let mut restorable: Vec<(String, u64)> = Vec::new();
    for (workspace, tips) in &merged_workspaces {
        let key = workspace.name.to_string();
        let (row, restore) = merged::archive_merged(
            output,
            environment,
            &passes.workspaces,
            workspace,
            tips,
            planned,
            served,
        );
        restorable.extend(restore);
        workspace_rows.push((key, Ok(row)));
    }
    for (key, result) in passes.run_except(output, environment, planned, served, &merged_set) {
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
