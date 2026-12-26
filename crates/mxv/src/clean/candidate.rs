//! One workspace that a clean considers: this module measures it, says
//! whether it is idle, picks those that a run cleans, and cleans one.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crumbkit::{Age, Call};
use multiverse::phase::host::TableEntry;
use multiverse::{
    DisposablePath, DisposableSource, Error, Git, KeptPath, Workspace, Workspaces, in_quotes,
};

use super::row::{CleanRow, CleanState, from_manifest, kept_text, named, skipped_reason};
use crate::caller::add_age;
use crate::calls;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::reclaim::{user_reason, users};
use crate::rows::joined;
use crate::units::Size;

/// One workspace that `clean` considers, measured.
pub(super) struct Candidate {
    /// The workspace.
    pub(super) workspace: Workspace,
    /// The disposable paths of its checkouts and their sizes.
    pub(super) paths: Vec<DisposablePath>,
    /// The paths that the disposable set matches and that mxv keeps.
    pub(super) kept: Vec<KeptPath>,
    /// Why a checkout's disposable set holds fewer globs than declared.
    warnings: Vec<String>,
    /// The bytes that its disposable paths take.
    pub(super) disposable: u64,
    /// When its checkouts last changed.
    pub(super) modified: Option<SystemTime>,
    /// Why it is not idle, or `None` when it is.
    pub(super) busy: Option<String>,
    /// The bytes that its whole directory takes.
    pub(super) bytes: u64,
    /// The units of it that run.
    pub(super) running: Vec<String>,
    /// The processes outside phase that work in it.
    pub(super) outside: Vec<(u32, PathBuf)>,
}

impl Candidate {
    /// Keeps each path that only the repository's own `mxv.toml` makes
    /// disposable, because `--yes` without `--disposable`, or
    /// `reclaim --need disk` without `--disposable`, gave no person a
    /// chance to confirm it, or because the question did not name it. The
    /// reason of each kept path names the command with which a person deletes
    /// it, as `holder`, the command that kept it, says.
    pub(super) fn hold_manifest_paths(&mut self, holder: Holder) {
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
    pub(super) fn row(
        &self,
        state: CleanState,
        reason: Option<String>,
        now: SystemTime,
    ) -> CleanRow {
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
            volumes: Vec::new(),
            services: None,
            secrets: 0,
            ignored: Vec::new(),
        }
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

/// Measures `workspace` and decides whether it is idle at `now`.
pub(super) fn measure(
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
pub(super) fn clean_one(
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

/// A command that keeps the paths that only a repository's own `mxv.toml`
/// declares disposable, with the `--idle` that the caller gave: `mxv clean
/// --yes` or `mxv reclaim --need disk=<SIZE>`, without `--disposable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Holder(pub(crate) Option<Duration>);

impl Holder {
    /// Returns how a person deletes a path of the workspace `name` that this
    /// command kept: the dry run that names the path with everything else that
    /// goes, and then `mxv clean`, which names it again and asks. A reclaim
    /// that keeps a path names them too, because `mxv reclaim --disposable`
    /// asks nothing and its rows name no path.
    pub(super) fn repair(self, name: &str) -> String {
        let mut words = vec!["clean".to_owned(), name.to_owned()];
        add_age(&mut words, self.0, false);
        let mut look = words.clone();
        look.extend(["--dry-run".to_owned(), "--long".to_owned()]);
        format!(
            "{} names what goes, this path included; {}",
            calls::ticked(&Call::typed(look)),
            calls::left_to_person(&Call::typed(words), "all of it")
        )
    }
}

/// Returns the indexes of the measured `entries` that a run deletes from:
/// with a `limit`, the idle ones that [`over_limit`] picks, and without
/// one, every idle one with a disposable directory.
pub(super) fn picked(
    entries: &[Result<Candidate, MxvFailure>],
    total: u64,
    limit: Option<u64>,
) -> Vec<usize> {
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
