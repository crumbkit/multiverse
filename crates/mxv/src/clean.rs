//! The verb `clean`, which runs the spring clean of the workspaces, and the
//! document it prints.
//!
//! `mxv clean --all` runs three passes, in this order. The repair pass
//! ([`repair`]) finishes each archive that stopped partway and deletes the
//! run files and phase run records that no record names. The disposable
//! pass deletes the disposable directories of idle workspaces. The archive
//! pass ([`archiving`]) archives each merged workspace as `mxv sweep`
//! does, and then each workspace idle for longer than `archive_idle`.
//! `mxv clean NAME...` runs the last two passes for the named workspaces,
//! and `--over-limit` runs only the disposable pass.
//!
//! A workspace is idle when none of its units run, no
//! other process, such as a `cargo build`, a shell or an editor, has its
//! working directory inside the workspace, and its checkouts have not
//! changed for the idle age, as
//! [`multiverse::DiskUsage::modified`] measures it. The idle age is
//! `--idle`, or else the config file's `clean_idle`, or else
//! [`DEFAULT_IDLE`]. `clean` measures every workspace it considers, which
//! reads each file of each one ([`candidate`]), so it is meant for an
//! occasional run, such as from a cron job. Nothing runs in the background.

use std::time::Duration;

use crumbkit::{Batch, Document, Run};
use multiverse::{Error, Git, Workspace, Workspaces, in_quotes};

use crate::caller::Caller;
use crate::cli::CleanArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::units::Size;
use crate::verbs::parse_name;

mod archiving;
mod candidate;
mod ending;
mod passes;
mod repair;
mod row;
#[cfg(test)]
mod tests;

pub(crate) use archiving::Archiving;
use candidate::Candidate;
pub(crate) use candidate::Holder;
pub(crate) use row::{CleanRow, CleanState};
use row::{CleanSummary, from_manifest, workspaces_text};

/// The idle age when neither `--idle` nor the config file's `clean_idle`
/// sets one: seven days.
pub(crate) const DEFAULT_IDLE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The document that `mxv clean` prints.
pub(crate) const CLEAN: Document<Batch<CleanRow, crumbkit::Error>> = Document::new(
    "mxv",
    "clean",
    1,
    "Each archive that the run finished, and each workspace that it considered, with the disposable directories it deleted, or whether it archived the workspace, or would on a dry run, and the bytes that this freed, or why it kept the workspace, and a failure for each archive, leftover or workspace that it could not finish, delete or clean.",
);

/// Returns the question that `clean` asks before it deletes the paths of
/// `picked`, which names each path that only a repository's `mxv.toml`
/// makes disposable, with its workspace.
fn question(picked: &[&Candidate]) -> String {
    let mut question = format!(
        "Delete the disposable directories of {}?",
        workspaces_text(picked.len())
    );
    let declared: Vec<String> = picked
        .iter()
        .flat_map(|candidate| {
            from_manifest(&candidate.paths)
                .into_iter()
                .map(|path| format!("{} in {}", in_quotes(&path), candidate.workspace.name))
        })
        .collect();
    if !declared.is_empty() {
        question.push_str(&format!(
            " This deletes {}, which only the repository's mxv.toml declares disposable.",
            declared.join(", ")
        ));
    }
    question
}

/// A workspace that `clean` selected, by its key, or the failure to find or
/// read it.
type Selected = (String, Result<Workspace, MxvFailure>);

/// Returns the key of each workspace that `names` selects, with the
/// workspace or the failure to find or read it: the named ones, in the
/// order given, or every workspace and every record that mxv cannot read.
fn selected(workspaces: &Workspaces<Git>, names: &[String]) -> Result<Vec<Selected>, MxvFailure> {
    if names.is_empty() {
        let records = workspaces.list()?;
        let mut found: Vec<Selected> = records
            .workspaces
            .into_iter()
            .map(|workspace| (workspace.name.to_string(), Ok(workspace)))
            .collect();
        found.extend(records.problems.into_iter().map(|problem| {
            let key = record_name(&problem);
            (key, Err(MxvFailure::from(problem)))
        }));
        return Ok(found);
    }
    Ok(names
        .iter()
        .map(|text| {
            let found = parse_name(text).and_then(|name| {
                workspaces.find(&name)?.ok_or(MxvFailure::NotFound {
                    name: name.to_string(),
                })
            });
            (text.clone(), found)
        })
        .collect())
}

/// Returns the name of the record that `problem` names, without `.json`.
pub(crate) fn record_name(problem: &Error) -> String {
    match problem {
        Error::CorruptRecord { path, .. }
        | Error::NewerRecord { path, .. }
        | Error::MismatchedRecord { path, .. }
        | Error::StateUnreadable { path, .. } => path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Error::RepositoryNotFound { .. }
        | Error::NoOrigin { .. }
        | Error::OriginRefused { .. }
        | Error::EmptyOrigin { .. }
        | Error::NoDefaultBranch { .. }
        | Error::OriginNoBranch { .. }
        | Error::ProgramMissing { .. }
        | Error::CommandFailed { .. }
        | Error::TimedOut { .. }
        | Error::Unwritable { .. }
        | Error::Inaccessible { .. }
        | Error::RecordMissing { .. }
        | Error::StateChanged { .. }
        | Error::TransitionRefused { .. }
        | Error::MismatchedCheckout { .. }
        | Error::WrongLock { .. }
        | Error::HostMismatch { .. }
        | Error::OtherHost { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. }
        | Error::ArchiveUnfinished { .. }
        | Error::ProcessUnstartable { .. }
        | Error::ProcessTable { .. }
        | Error::UnsupportedOs { .. }
        | Error::Busy { .. }
        | Error::GrantsBusy { .. }
        | Error::DatedNamesTaken { .. }
        | Error::StoppedRestoreHoldsOtherFiles { .. }
        | Error::MirrorBusy { .. }
        | Error::MirrorFetchFailed { .. }
        | Error::SshRefused { .. }
        | Error::TemplateInvalid { .. }
        | Error::TemplateAmbiguous { .. }
        | Error::ManifestUntrusted { .. }
        | Error::NoFreePort { .. }
        | Error::DockerMissing { .. }
        | Error::DockerComposeMissing { .. }
        | Error::DockerNoAddressPool { .. }
        | Error::DockerUnavailable { .. }
        | Error::DockerFailed { .. }
        | Error::DockerForeign { .. }
        | Error::KeychainRefused { .. }
        | Error::Phase { .. } => String::new(),
        _ => String::new(),
    }
}

/// How much of the disposable directories a run of [`run`] deletes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Limit {
    /// Every idle workspace's.
    Every,
    /// Those of idle workspaces, oldest first, until the disposable
    /// directories of every workspace take no more than these bytes, as
    /// `--over-limit` cleans down to the config file's `max_disposable`.
    Total(u64),
    /// Those of idle workspaces, oldest first, until they free these bytes,
    /// as `mxv reclaim --need disk=<SIZE>` asks.
    Free(u64),
}

/// What a run of [`run`] cleans, and how it asks.
pub(crate) struct Selection<'a> {
    /// The names of the workspaces to clean, or none for every workspace.
    pub(crate) names: &'a [String],
    /// How much it deletes.
    pub(crate) limit: Limit,
    /// The idle age, or `None` for the config file's `clean_idle`, or else
    /// [`DEFAULT_IDLE`].
    pub(crate) idle: Option<Duration>,
    /// The command that keeps each path that only a repository's own
    /// `mxv.toml` declares disposable, because no person confirms it, or
    /// `None` when the run deletes those paths too.
    pub(crate) hold: Option<Holder>,
    /// The `--yes` that answers the question before it deletes, or `None`
    /// when it asks no question.
    pub(crate) ask: Option<crumbkit::Yes>,
    /// Whether the run first finishes the archives that stopped partway
    /// and deletes the derived state that no record names.
    pub(crate) repair: bool,
    /// Which workspaces the run archives last.
    pub(crate) archive: Archiving,
}

/// What a run of [`run`] did with each archive and workspace it
/// considered.
pub(crate) struct Cleaned {
    /// The key of each row or failure, in the order of `results`.
    pub(crate) keys: Vec<String>,
    /// The row or the failure of each archive and workspace: the repair
    /// pass's first, then the cleaned, the archived and the kept
    /// workspaces.
    pub(crate) results: Vec<Result<CleanRow, crumbkit::Error>>,
    /// The bytes that the run freed, or would free on a dry run.
    pub(crate) freed: u64,
    /// What the run prints after its rows.
    summary: String,
}

/// Runs the passes of `mxv clean` for the workspaces that `args` selects,
/// after the person confirms, or reports what they would do on a dry run.
/// An archive, leftover or workspace that mxv cannot find, read, finish,
/// delete or clean becomes a failure of the batch, and the run goes on
/// with the others.
pub(crate) fn clean(
    output: &mut Run,
    environment: &Environment,
    args: &CleanArgs,
    caller: &Caller,
    served: &mut Served,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    let (limit, archive) = if args.over_limit {
        let config = environment.config()?;
        let limit = config.max_disposable.ok_or(MxvFailure::NoLimit {
            path: environment.config_file()?,
            idle: args.idle,
            disposable: args.disposable,
        })?;
        (Limit::Total(limit), Archiving::Off)
    } else {
        (Limit::Every, Archiving::MergedAndIdle)
    };
    let cleaned = run(
        output,
        environment,
        &Selection {
            names: &args.names,
            limit,
            idle: args.idle,
            // `Yes` hides its flag, and only its default holds no `--yes`.
            hold: (args.yes != crumbkit::Yes::default() && !args.disposable)
                .then_some(Holder(args.idle)),
            ask: Some(args.yes),
            repair: args.all,
            archive,
        },
        served,
    )?;
    let mut batch = Batch::new(&["clean"], "names", &cleaned.keys);
    for result in cleaned.results {
        batch.push(caller.told(result));
    }
    Ok(batch.note(crate::question::lines(&cleaned.summary)))
}

/// Runs the passes that `plan` selects, or reports what they would do on a
/// dry run, and returns what the run did with each archive and workspace
/// it considered. The run plans every pass and asks its one question
/// before it changes anything.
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
        let archived = passes.archived_candidates();
        if let Some(text) = whole_question(&passes.repairs, &picked, &archived) {
            crate::question::confirm(output, yes, &text)?;
        }
    }
    let (mut ordered, derived) = repair::run(
        output,
        environment,
        &passes.workspaces,
        &passes.repairs,
        planned,
        plan.archive == Archiving::Idle,
        served,
    );
    let total = passes.total;
    let person = passes.repairs.person_lines();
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
    let summary = match plan.limit {
        Limit::Total(limit) => CleanSummary {
            freed: Size(freed),
            disposable: Size(total),
            limit: Some(Size(limit)),
            planned,
        }
        .to_string(),
        Limit::Every | Limit::Free(_) => tally.summary(derived, &person, planned),
    };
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
/// failures, as the passes ran.
fn rank(result: &Result<CleanRow, crumbkit::Error>) -> u8 {
    match result {
        Ok(row) => match row.state {
            CleanState::Finished | CleanState::WouldFinish => 0,
            CleanState::Cleaned | CleanState::WouldClean => 1,
            CleanState::Archived | CleanState::WouldArchive => 2,
            CleanState::Kept => 3,
        },
        Err(_) => 3,
    }
}

/// Returns the one question that `mxv clean` asks before it changes
/// anything: what the repair pass finishes and deletes, the question about
/// the disposable directories of `picked`, and the workspaces that the
/// archive pass archives, and last what a yes does, or `None` when the run
/// changes nothing.
fn whole_question(
    repairs: &repair::Repairs,
    picked: &[&Candidate],
    archived: &[(&Candidate, &archiving::Why)],
) -> Option<String> {
    let mut lines = repairs.question_lines();
    if !picked.is_empty() {
        lines.push(question(picked));
    }
    if !archived.is_empty() {
        lines.push(archiving::question(archived));
    }
    if lines.is_empty() {
        return None;
    }
    lines.push(ending::last_line(repairs, picked, archived));
    Some(lines.join("\n"))
}
