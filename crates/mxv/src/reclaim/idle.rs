//! Says whether a running workspace is idle, who uses it, and what stopping
//! it frees.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crumbkit::Age;
use multiverse::phase::host::TableEntry;
use multiverse::{Footprint, Git, Runs, Workspace, Workspaces};

use super::row::{ReclaimRow, ReclaimState};
use crate::clock;
use crate::failures::MxvFailure;
use crate::units::Size;

/// Whether stopping a container returns its resident memory to the host
/// at once. On macOS containers run in Docker Desktop's virtual machine,
/// which keeps the memory that they free for a while, so mxv reports
/// their memory and does not count it towards a need.
const CONTAINERS_RETURN_MEMORY: bool = !cfg!(target_os = "macos");

/// Returns the bytes that stopping a workspace frees towards a need: the
/// resident memory of its processes, `processes`, and of its containers,
/// `containers`, when `containers_count` says that stopping a container
/// returns its memory to the host.
pub(crate) const fn counted(processes: u64, containers: u64, containers_count: bool) -> u64 {
    if containers_count {
        processes.saturating_add(containers)
    } else {
        processes
    }
}

/// The facts about one running workspace that decide whether it is idle.
#[derive(Debug)]
pub(crate) struct Facts {
    /// Whether `mxv pin` pinned the workspace.
    pub(crate) pinned: bool,
    /// When a file of its checkouts, a commit or a staged change last
    /// changed, or `None` when none did or the run did not measure it.
    pub(crate) modified: Option<SystemTime>,
    /// When an mxv command last named the workspace, or `None`.
    pub(crate) touched: Option<SystemTime>,
    /// Each process outside phase whose working directory is inside the
    /// workspace, with that directory.
    pub(crate) users: Vec<(u32, PathBuf)>,
}

/// Whether a running workspace is idle.
#[derive(Debug)]
pub(crate) enum Verdict {
    /// The workspace is idle.
    Idle {
        /// When it was last active, or `None` when nothing it records says.
        active: Option<SystemTime>,
        /// Why it counts as idle, in a sentence.
        why: String,
    },
    /// The workspace is in use, for this reason.
    InUse(String),
}

/// Returns how long ago `time` was at `now`, or the reason that mxv cannot
/// tell when `time` is after `now`. `what` names the event.
fn elapsed(
    time: Option<SystemTime>,
    now: SystemTime,
    what: &str,
) -> Result<Option<Duration>, String> {
    let Some(time) = time else {
        return Ok(None);
    };
    now.duration_since(time).map(Some).map_err(|_| {
        format!(
            "{what} after the current time, so mxv cannot tell how long the workspace has been idle"
        )
    })
}

/// Returns whether the workspace that `facts` describes is idle at `now`
/// for the idle age `stop_idle`. A pinned workspace and one that a process
/// outside phase works in are in use whatever their times say.
pub(crate) fn idle(facts: &Facts, now: SystemTime, stop_idle: Duration) -> Verdict {
    if facts.pinned {
        return Verdict::InUse("it is pinned; mxv unpin lets reclaim stop it".to_owned());
    }
    if let Some(reason) = user_reason(&facts.users) {
        return Verdict::InUse(reason);
    }
    let changed = match elapsed(facts.modified, now, "a file of its checkouts changed") {
        Ok(changed) => changed,
        Err(reason) => return Verdict::InUse(reason),
    };
    let named = match elapsed(facts.touched, now, "an mxv command named it") {
        Ok(named) => named,
        Err(reason) => return Verdict::InUse(reason),
    };
    let idle_age = Age::compact(stop_idle);
    if let Some(changed) = changed.filter(|changed| *changed < stop_idle) {
        return Verdict::InUse(format!(
            "its checkouts changed {} ago, within the idle age of {idle_age}",
            Age::compact(changed)
        ));
    }
    if let Some(named) = named.filter(|named| *named < stop_idle) {
        return Verdict::InUse(format!(
            "an mxv command named it {} ago, within the idle age of {idle_age}",
            Age::compact(named)
        ));
    }
    let unchanged = changed.map_or_else(
        || "its checkouts, commits and staged changes have not changed".to_owned(),
        |changed| {
            format!(
                "its checkouts, commits and staged changes are unchanged for {}",
                Age::compact(changed)
            )
        },
    );
    let untouched = named.map_or_else(
        || "no mxv command has named it".to_owned(),
        |named| format!("no mxv command named it for {}", Age::compact(named)),
    );
    Verdict::Idle {
        active: facts.modified.max(facts.touched),
        why: format!("{unchanged}, {untouched}, and no process outside phase works in it"),
    }
}

/// Returns whether measuring the workspace that `facts` describes must
/// walk its checkouts for when they last changed, which reads each of
/// their files. A workspace that is pinned, that a process outside phase
/// works in, or that an mxv command named within the idle age `stop_idle`
/// at `now` is in use whatever the walk finds, so it skips the walk.
pub(crate) fn walks(facts: &Facts, now: SystemTime, stop_idle: Duration) -> bool {
    let named_recently = matches!(
        elapsed(facts.touched, now, "an mxv command named it"),
        Ok(Some(named)) if named < stop_idle
    );
    !facts.pinned && facts.users.is_empty() && !named_recently
}

/// Returns why a workspace that a run measured as idle must not stop, from
/// `facts`, which mxv read again under the workspace's lock, or `None`
/// when it is still idle. `facts` is `None` when nothing of the workspace
/// runs any longer. `touched` is when an mxv command last named it, as the
/// run read it, and `now` and `stop_idle` are the time and the idle age.
pub(crate) fn recheck(
    facts: Option<&Facts>,
    touched: Option<SystemTime>,
    now: SystemTime,
    stop_idle: Duration,
) -> Option<String> {
    let Some(facts) = facts else {
        return Some("its units stopped before mxv reached it".to_owned());
    };
    if facts.pinned {
        return Some("it was pinned after mxv measured it".to_owned());
    }
    if facts.touched > touched {
        return Some("an mxv command named it after mxv measured it".to_owned());
    }
    match idle(facts, now, stop_idle) {
        Verdict::Idle { .. } => None,
        Verdict::InUse(reason) => Some(format!(
            "{reason}, which mxv found when it checked again under the workspace's lock"
        )),
    }
}

/// Returns the entries of `table` that phase runs for a workspace whose
/// host processes are `apps`: each app, its keeper, which is the app's
/// parent, and every process that descends from either or is in an app's
/// process group. A parent of 1 or 0 belongs to the system and never
/// counts as a keeper.
pub(crate) fn owned<'t>(
    table: &'t [TableEntry],
    apps: &[u32],
) -> impl Iterator<Item = &'t TableEntry> {
    let parents: BTreeMap<u32, u32> = table
        .iter()
        .map(|entry| (entry.pid, entry.parent))
        .collect();
    let mut roots: BTreeSet<u32> = apps.iter().copied().collect();
    roots.extend(
        apps.iter()
            .filter_map(|app| parents.get(app).copied())
            .filter(|parent| *parent > 1),
    );
    let groups: BTreeSet<u32> = apps.iter().copied().collect();
    table.iter().filter(move |entry| {
        if groups.contains(&entry.group) {
            return true;
        }
        // Each step goes to a parent, and the table holds each pid once, so
        // a walk longer than the table has met a loop and stops.
        let mut pid = entry.pid;
        for _ in 0..=parents.len() {
            if roots.contains(&pid) {
                return true;
            }
            match parents.get(&pid) {
                Some(parent) if *parent > 1 && *parent != pid => pid = *parent,
                _ => return false,
            }
        }
        false
    })
}

/// Returns each process of `table` whose working directory is inside
/// `dir`, a workspace's directory, which it canonicalizes when it can, and
/// that neither phase runs for the workspace's host processes `apps` nor is
/// mxv itself, `own`, with that directory.
pub(crate) fn users(
    table: &[TableEntry],
    dir: &Path,
    apps: &[u32],
    own: u32,
) -> Vec<(u32, PathBuf)> {
    let dir = &dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let phase: BTreeSet<u32> = owned(table, apps).map(|entry| entry.pid).collect();
    table
        .iter()
        .filter(|entry| entry.pid != own && !phase.contains(&entry.pid))
        .filter_map(|entry| {
            let inside = entry.dir.as_ref().filter(|found| found.starts_with(dir))?;
            Some((entry.pid, inside.clone()))
        })
        .collect()
}

/// Returns the sentence that names the first of `users`, the processes
/// outside phase that work in a workspace, or `None` when there are none.
pub(crate) fn user_reason(users: &[(u32, PathBuf)]) -> Option<String> {
    users.first().map(|(pid, dir)| {
        format!(
            "process {pid} outside phase works in it, in {}",
            crate::question::seen(dir)
        )
    })
}

/// Returns the bytes that the processes of `table` that phase runs for the
/// host processes `apps` hold resident.
fn resident(table: &[TableEntry], apps: &[u32]) -> u64 {
    owned(table, apps)
        .filter_map(|entry| entry.resident)
        .fold(0_u64, u64::saturating_add)
}

/// One workspace that a memory reclaim considered.
pub(super) struct Measured {
    /// The workspace.
    pub(super) workspace: Workspace,
    /// When an mxv command last named it, as the run read it.
    touched: Option<SystemTime>,
    /// Whether it is idle, or `None` when nothing of it runs.
    pub(super) verdict: Option<Verdict>,
    /// The bytes that stopping it frees towards the need, measured for an
    /// idle one.
    pub(super) bytes: u64,
    /// The resident memory of its containers, measured for an idle one.
    pub(super) containers: u64,
}

impl Measured {
    /// Returns the row of the workspace in `state`, with `freed` bytes and
    /// `reason`.
    pub(super) fn row(
        &self,
        state: ReclaimState,
        freed: u64,
        reason: String,
        now: SystemTime,
    ) -> ReclaimRow {
        let containers = if matches!(state, ReclaimState::Stopped | ReclaimState::WouldStop) {
            self.containers
        } else {
            0
        };
        let active = match &self.verdict {
            Some(Verdict::Idle { active, .. }) => *active,
            _ => None,
        };
        ReclaimRow {
            name: self.workspace.name.to_string(),
            state,
            freed: Size(freed),
            containers: Size(containers),
            active: active.map(|time| Age::since(time, now)),
            reason: Some(reason),
        }
    }
}

/// What a memory reclaim reads once for every workspace.
pub(super) struct Machine {
    /// The run files of every workspace.
    pub(super) runs: Runs,
    /// The workspaces, to measure when a checkout last changed.
    pub(super) workspaces: Workspaces<Git>,
    /// The process table.
    pub(super) table: Vec<TableEntry>,
    /// The idle age.
    pub(super) stop_idle: Duration,
    /// The time the run started.
    pub(super) now: SystemTime,
}

impl Machine {
    /// Reads the facts that decide whether `workspace`, whose processes
    /// and containers are `footprint`, is idle at `now`, from the process
    /// table `table`.
    fn facts(
        &self,
        workspace: &Workspace,
        footprint: &Footprint,
        table: &[TableEntry],
        now: SystemTime,
    ) -> Result<Facts, MxvFailure> {
        let mut facts = Facts {
            pinned: workspace.pinned,
            modified: None,
            touched: self.runs.touched(&workspace.name),
            users: users(table, &workspace.path, &footprint.pids, std::process::id()),
        };
        if walks(&facts, now, self.stop_idle) {
            facts.modified = self.workspaces.disk_usage(workspace)?.modified;
        }
        Ok(facts)
    }

    /// Measures `workspace` and decides whether it is idle.
    pub(super) fn measure(&self, workspace: Workspace) -> Result<Measured, MxvFailure> {
        let mut measured = Measured {
            touched: None,
            verdict: None,
            bytes: 0,
            containers: 0,
            workspace,
        };
        let workspace = &measured.workspace;
        if self.runs.running(workspace)?.is_empty() {
            return Ok(measured);
        }
        let footprint = self.runs.footprint(workspace)?;
        let facts = self.facts(workspace, &footprint, &self.table, self.now)?;
        let verdict = idle(&facts, self.now, self.stop_idle);
        if matches!(verdict, Verdict::Idle { .. }) {
            let processes = resident(&self.table, &footprint.pids);
            measured.containers = self.runs.container_memory(&footprint)?;
            measured.bytes = counted(processes, measured.containers, CONTAINERS_RETURN_MEMORY);
        }
        measured.touched = facts.touched;
        measured.verdict = Some(verdict);
        Ok(measured)
    }

    /// Reads again, under the workspace's lock, whether `workspace`, which
    /// the run measured as `measured` and which now runs `running`, is
    /// still idle, and returns why it is not, or `None`.
    pub(super) fn recheck(
        &self,
        measured: &Measured,
        workspace: &Workspace,
        running: &[String],
    ) -> Result<Option<String>, MxvFailure> {
        let now = clock::wall_now();
        if running.is_empty() {
            return Ok(recheck(None, measured.touched, now, self.stop_idle));
        }
        let table = multiverse::process_table()?;
        let footprint = self.runs.footprint(workspace)?;
        let facts = self.facts(workspace, &footprint, &table, now)?;
        Ok(recheck(Some(&facts), measured.touched, now, self.stop_idle))
    }
}
