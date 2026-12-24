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
//! reads each file of each one, so it is meant for an occasional run, such
//! as from a cron job. Nothing runs in the background.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crumbkit::{Age, Batch, Call, Document, Row, Run};
use multiverse::in_quotes;
use multiverse::phase::host::TableEntry;
use multiverse::{DisposablePath, DisposableSource, Error, Git, KeptPath, Workspace, Workspaces};
use schemars::JsonSchema;
use serde::Serialize;

use crate::caller::{Caller, add_age};
use crate::calls;
use crate::cli::CleanArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::reclaim::{user_reason, users};
use crate::rows::joined;
use crate::units::Size;
use crate::verbs::parse_name;

mod archiving;
mod passes;
mod repair;
#[cfg(test)]
mod tests;

pub(crate) use archiving::Archiving;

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

/// What `mxv clean` does with one workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CleanState {
    /// The run deleted the workspace's disposable directories.
    Cleaned,
    /// A dry run would delete the workspace's disposable directories.
    WouldClean,
    /// The run finished an archive that an earlier run had stopped
    /// partway, as `mxv archive -w NAME` finishes it.
    Finished,
    /// A dry run would finish an archive that stopped partway.
    WouldFinish,
    /// The run archived the workspace.
    Archived,
    /// A dry run would archive the workspace.
    WouldArchive,
    /// The run keeps the workspace's disposable directories, for the
    /// reason that the row gives.
    Kept,
}

/// One workspace, as `mxv clean` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct CleanRow {
    /// The workspace's name.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    pub(crate) name: String,
    /// `finished` when the run finished an archive that stopped partway,
    /// `cleaned` when it deleted the workspace's disposable directories,
    /// `archived` when it archived the workspace, `would_finish`,
    /// `would_clean` or `would_archive` on a dry run, or `kept`.
    #[row(column)]
    pub(crate) state: CleanState,
    /// The bytes that the run freed, measured before and after each
    /// deletion, or the bytes that the disposable directories take on a dry
    /// run, which is 0 for a workspace that the run kept. For an archived
    /// workspace it is the bytes that its directory took. A file with a
    /// hard link outside the deleted directory frees nothing.
    #[row(column)]
    pub(crate) freed: Size,
    /// The bytes that the workspace's disposable directories took on disk
    /// before the run.
    #[row(column)]
    disposable: Size,
    /// When a file or directory of the workspace's checkouts outside the
    /// disposable directories, or a commit or staged change, last changed,
    /// or null when none exists.
    #[row(column)]
    pub(crate) modified: Option<Age>,
    /// Why the run kept the workspace's disposable directories, or some of
    /// them, or null.
    #[row(column)]
    pub(crate) reason: Option<String>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest, or null.
    #[row(column)]
    warnings: Option<String>,
    /// Each disposable path that the run deleted, or would delete, with its
    /// checkout's name in front, such as `app: target/`.
    #[row(long)]
    paths: Vec<String>,
    /// Each path that the disposable set matches and that the run kept,
    /// with the reason, such as a directory that holds a `.git` entry.
    #[row(long)]
    skipped: Vec<String>,
    /// The paths of `paths` that only the repository's own `mxv.toml`
    /// declares disposable, which the prompt named.
    #[row(long)]
    manifest_paths: Vec<String>,
}

/// The note that `mxv clean` prints after its rows: the bytes freed and
/// how the total compares with the limit.
struct CleanSummary {
    /// The bytes that the run freed, or would free on a dry run.
    freed: Size,
    /// The bytes that the disposable directories of the workspaces that the
    /// run considered took before it.
    disposable: Size,
    /// The config file's `max_disposable`, which `--over-limit` cleans
    /// down to, or `None` without `--over-limit`.
    limit: Option<Size>,
    /// Whether the run is a dry run, which deleted nothing.
    planned: bool,
}

/// Prints how many bytes the run freed, and how the total compares with
/// the limit.
impl fmt::Display for CleanSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (frees, deletes) = if self.planned {
            ("would free", "would delete")
        } else {
            ("freed", "deleted")
        };
        write!(
            formatter,
            "mxv {frees} {}. The disposable directories took {} before the run",
            self.freed, self.disposable
        )?;
        match self.limit {
            Some(limit) if self.disposable > limit => {
                write!(formatter, ", over the limit of {limit}.")
            }
            Some(limit) => write!(
                formatter,
                ", within the limit of {limit}, so mxv {deletes} nothing."
            ),
            None => formatter.write_str("."),
        }
    }
}

/// One workspace that `clean` considers, measured.
struct Candidate {
    /// The workspace.
    workspace: Workspace,
    /// The disposable paths of its checkouts and their sizes.
    paths: Vec<DisposablePath>,
    /// The paths that the disposable set matches and that mxv keeps.
    kept: Vec<KeptPath>,
    /// Why a checkout's disposable set holds fewer globs than declared.
    warnings: Vec<String>,
    /// The bytes that its disposable paths take.
    disposable: u64,
    /// When its checkouts last changed.
    modified: Option<SystemTime>,
    /// Why it is not idle, or `None` when it is.
    busy: Option<String>,
    /// The bytes that its whole directory takes.
    bytes: u64,
    /// The units of it that run.
    running: Vec<String>,
    /// The processes outside phase that work in it.
    outside: Vec<(u32, PathBuf)>,
}

impl Candidate {
    /// Keeps each path that only the repository's own `mxv.toml` makes
    /// disposable, because `--yes` without `--disposable`, or
    /// `reclaim --need disk` without `--disposable`, gave no person a
    /// chance to confirm it. The reason of each kept path names the command
    /// with which a person deletes it, as `holder`, the command that kept it,
    /// says.
    fn hold_manifest_paths(&mut self, holder: Holder) {
        let (held, paths): (Vec<DisposablePath>, Vec<DisposablePath>) = self
            .paths
            .drain(..)
            .partition(|found| found.source == DisposableSource::Manifest);
        self.paths = paths;
        let repair = holder.repair(self.workspace.name.as_str());
        for found in held {
            self.disposable = self.disposable.saturating_sub(found.bytes);
            self.kept.push(KeptPath::new(
                found.checkout,
                found.path,
                format!(
                    "only the repository's mxv.toml declares it disposable, and no person confirmed it; {repair}"
                ),
            ));
        }
    }

    /// Returns the row of the candidate in `state`, with `reason`.
    fn row(&self, state: CleanState, reason: Option<String>, now: SystemTime) -> CleanRow {
        let deletes = state != CleanState::Kept;
        CleanRow {
            name: self.workspace.name.to_string(),
            state,
            freed: Size(if deletes { self.disposable } else { 0 }),
            disposable: Size(self.disposable),
            modified: self.modified.map(|time| Age::since(time, now)),
            reason: reason.or_else(|| skipped_reason(&self.kept)),
            warnings: joined(&self.warnings),
            paths: if deletes {
                self.paths.iter().map(named).collect()
            } else {
                Vec::new()
            },
            skipped: self.kept.iter().map(kept_text).collect(),
            manifest_paths: if deletes {
                from_manifest(&self.paths)
            } else {
                Vec::new()
            },
        }
    }
}

/// Returns `found` with its checkout's name in front, such as
/// `app: target/`.
fn named(found: &DisposablePath) -> String {
    format!("{}: {}", found.checkout, found.path)
}

/// Returns each path of `paths` that only the repository's own `mxv.toml`
/// makes disposable, with its checkout's name in front.
fn from_manifest(paths: &[DisposablePath]) -> Vec<String> {
    paths
        .iter()
        .filter(|found| found.source == DisposableSource::Manifest)
        .map(named)
        .collect()
}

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

/// Returns `kept` with its checkout's name in front and its reason, such
/// as `app: node_modules/, because it holds the git entry ...`.
fn kept_text(kept: &KeptPath) -> String {
    format!(
        "{}: {}, because {}",
        in_quotes(&kept.checkout),
        in_quotes(&kept.path),
        kept.reason
    )
}

/// Returns the reason of a row that kept the paths `kept`, or `None` when
/// it kept none.
fn skipped_reason(kept: &[KeptPath]) -> Option<String> {
    (!kept.is_empty()).then(|| {
        let texts: Vec<String> = kept.iter().map(kept_text).collect();
        format!("mxv kept {}", texts.join("; "))
    })
}

/// Returns `count` workspaces as words.
fn workspaces_text(count: usize) -> String {
    if count == 1 {
        "1 workspace".to_owned()
    } else {
        format!("{count} workspaces")
    }
}

/// Returns why the workspace whose processes `running` names, in which the
/// processes outside phase `users` work, and whose checkouts last changed at
/// `modified` is not idle at `now` for the idle age `idle`, or `None` when it
/// is idle.
pub(crate) fn busy(
    running: &[String],
    users: &[(u32, PathBuf)],
    modified: Option<SystemTime>,
    now: SystemTime,
    idle: Duration,
) -> Option<String> {
    if !running.is_empty() {
        return Some(format!("its units run: {}", running.join(", ")));
    }
    if let Some(reason) = user_reason(users) {
        return Some(reason);
    }
    let Ok(elapsed) = now.duration_since(modified?) else {
        return Some(
            "a file of its checkout changed after the current time, so mxv cannot tell how long the workspace has been idle".to_owned(),
        );
    };
    (elapsed < idle).then(|| {
        format!(
            "its checkout changed {} ago, within the idle age of {}",
            Age::compact(elapsed),
            Age::compact(idle)
        )
    })
}

/// Returns the indexes of the idle `candidates` that `--over-limit`
/// cleans: the oldest first, one by one, until the disposable bytes of
/// every workspace, `total`, minus the bytes of those picked, are no more
/// than `limit`.
pub(crate) fn over_limit(
    candidates: &[(Option<SystemTime>, u64, bool)],
    total: u64,
    limit: u64,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..candidates.len())
        .filter(|index| {
            candidates
                .get(*index)
                .is_some_and(|(_, bytes, idle)| *idle && *bytes > 0)
        })
        .collect();
    order.sort_by_key(|index| candidates.get(*index).map(|(modified, _, _)| *modified));
    let mut remaining = total;
    let mut picked = Vec::new();
    for index in order {
        if remaining <= limit {
            break;
        }
        if let Some((_, bytes, _)) = candidates.get(index) {
            remaining = remaining.saturating_sub(*bytes);
            picked.push(index);
        }
    }
    picked
}

/// Returns why `--over-limit` kept an idle workspace with disposable
/// directories: the total was within `limit`, or cleaning workspaces that
/// were unchanged longer brought it there.
pub(crate) fn within_limit_reason(total: u64, limit: u64) -> String {
    if total <= limit {
        format!(
            "the disposable directories of every workspace take {}, within the limit of {}",
            Size(total),
            Size(limit)
        )
    } else {
        format!(
            "cleaning the workspaces that were unchanged longer brings the total within the limit of {}",
            Size(limit)
        )
    }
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
fn record_name(problem: &Error) -> String {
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

/// Measures `workspace` and decides whether it is idle at `now`.
fn measure(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    workspace: Workspace,
    table: &[TableEntry],
    now: SystemTime,
    idle: Duration,
) -> Result<Candidate, MxvFailure> {
    processes::refuse_unfinished(&workspace, Some(&environment.mirrors()?))?;
    let usage = workspaces.disk_usage(&workspace)?;
    let running = processes::running(environment, &workspace)?;
    // No phase pids: `busy` checks `running` first, so a workspace with
    // running phase processes never reaches the outside-process reason.
    let outside = users(table, &workspace.path, &[], std::process::id());
    Ok(Candidate {
        busy: busy(&running, &outside, usage.modified, now, idle),
        disposable: usage.disposable_bytes,
        modified: usage.modified,
        paths: usage.disposable,
        kept: usage.kept,
        warnings: usage.warnings,
        bytes: usage.bytes,
        running,
        outside,
        workspace,
    })
}

/// Takes the lock of `candidate`'s workspace, checks again that it is
/// idle, deletes its planned paths, and returns its row, or the failure of
/// a workspace whose paths could not all be deleted, with the bytes freed.
fn clean_one(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    idle: Duration,
    now: SystemTime,
) -> (Result<CleanRow, MxvFailure>, u64) {
    let name = candidate.workspace.name.to_string();
    let lock = match processes::lock(environment, &candidate.workspace.name) {
        Ok(lock) => lock,
        Err(MxvFailure::Library(Error::Busy { .. })) => {
            let reason = "another mxv command holds the workspace's lock".to_owned();
            return (Ok(candidate.row(CleanState::Kept, Some(reason), now)), 0);
        }
        Err(failure) => return (Err(failure), 0),
    };
    let result = workspaces.clean(&candidate.workspace, &candidate.paths, |fresh| {
        let running = processes::running(environment, &candidate.workspace)?;
        let table = multiverse::process_table().map_err(MxvFailure::from)?;
        let users = users(&table, &candidate.workspace.path, &[], std::process::id());
        Ok::<_, MxvFailure>(busy(
            &running,
            &users,
            fresh.modified,
            clock::wall_now(),
            idle,
        ))
    });
    drop(lock);
    let cleaned = match result {
        Ok(cleaned) => cleaned,
        Err(failure) => return (Err(failure), 0),
    };
    if let Some(reason) = cleaned.busy {
        let reason = format!("the workspace became busy before mxv deleted anything: {reason}");
        return (Ok(candidate.row(CleanState::Kept, Some(reason), now)), 0);
    }
    let freed = cleaned
        .deleted
        .iter()
        .map(|found| found.bytes)
        .chain(cleaned.failed.iter().map(|failed| failed.bytes))
        .fold(0_u64, u64::saturating_add);
    let deleted: Vec<String> = cleaned.deleted.iter().map(named).collect();
    if let Some(first) = cleaned.failed.first() {
        let failure = MxvFailure::PartlyCleaned {
            name,
            path: first.failed.clone(),
            deleted,
            failed: cleaned
                .failed
                .iter()
                .map(|failed| {
                    format!(
                        "{}: {}, at {}: {}",
                        in_quotes(&failed.checkout),
                        in_quotes(&failed.path),
                        in_quotes(&failed.failed.display()),
                        failed.error
                    )
                })
                .collect(),
            freed,
        };
        return (Err(failure), freed);
    }
    let mut row = candidate.row(CleanState::Cleaned, None, now);
    row.freed = Size(freed);
    row.manifest_paths = from_manifest(&cleaned.deleted);
    row.paths = deleted;
    row.warnings = joined(&cleaned.warnings);
    let mut kept = candidate.kept.clone();
    kept.extend(
        cleaned
            .kept
            .into_iter()
            .filter(|path| !candidate.kept.contains(path)),
    );
    row.reason = skipped_reason(&kept);
    row.skipped = kept.iter().map(kept_text).collect();
    (Ok(row), freed)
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

/// The command that keeps the paths that only a repository's own
/// `mxv.toml` declares disposable, which decides the repair that a kept
/// path's reason names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// `mxv clean --yes` without `--disposable`, with the `--idle` that the
    /// caller gave.
    Clean(Option<Duration>),
    /// `mxv reclaim --need disk=<SIZE>` without `--disposable`, with the bytes
    /// and the `--idle` that the caller gave.
    Reclaim(u64, Option<Duration>),
}

impl Holder {
    /// Returns how a person deletes a path of the workspace `name` that this
    /// command kept: the dry run that names it with everything else that goes,
    /// and then the command. `mxv clean` without `--yes` asks about the path,
    /// and `mxv reclaim` asks nothing.
    fn repair(self, name: &str) -> String {
        let (mut words, idle) = match self {
            Self::Clean(idle) => (vec!["clean".to_owned(), name.to_owned()], idle),
            Self::Reclaim(need, idle) => {
                let need = format!("disk={need}B");
                (vec!["reclaim".to_owned(), "--need".to_owned(), need], idle)
            }
        };
        add_age(&mut words, idle, matches!(self, Self::Reclaim(..)));
        let goes = match self {
            Self::Clean(_) => "all of it",
            Self::Reclaim(..) => "all of it without a question",
        };
        let mut look = words.clone();
        look.push("--dry-run".to_owned());
        format!(
            "{} names what goes, this path included; {}",
            calls::ticked(&Call::typed(look)),
            calls::left_to_person(&Call::typed(words), goes)
        )
    }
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
                .then_some(Holder::Clean(args.idle)),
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
/// archive pass archives, or `None` when the run changes nothing.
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
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Returns the indexes of the measured `entries` that a run deletes from:
/// with a `limit`, the idle ones that [`over_limit`] picks, and without
/// one, every idle one with a disposable directory.
fn picked(entries: &[Result<Candidate, MxvFailure>], total: u64, limit: Option<u64>) -> Vec<usize> {
    let Some(limit) = limit else {
        return (0..entries.len())
            .filter(|index| match entries.get(*index) {
                Some(Ok(candidate)) => candidate.busy.is_none() && !candidate.paths.is_empty(),
                _ => false,
            })
            .collect();
    };
    let measured: Vec<usize> = (0..entries.len())
        .filter(|index| matches!(entries.get(*index), Some(Ok(_))))
        .collect();
    let shapes: Vec<_> = measured
        .iter()
        .filter_map(|index| match entries.get(*index) {
            Some(Ok(candidate)) => Some((
                candidate.modified,
                candidate.disposable,
                candidate.busy.is_none(),
            )),
            _ => None,
        })
        .collect();
    over_limit(&shapes, total, limit)
        .into_iter()
        .filter_map(|at| measured.get(at).copied())
        .collect()
}
