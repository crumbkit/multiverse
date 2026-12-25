//! The archive pass of `mxv clean`: it archives each merged workspace as
//! `mxv sweep` does, deleting its docker volumes, and then each workspace
//! idle for longer than the config file's `archive_idle`, keeping its
//! volumes. It never archives a pinned workspace. `mxv reclaim --need
//! disk` runs only the idle half, oldest first, until the need is met,
//! because the merged check fetches origin and asks `gh`.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime};

use crumbkit::{Age, Run};
use multiverse::{ArchivePlanned, Git, GitHub, Mode, Verdict, WorkspaceState, Workspaces};

use super::candidate::{Candidate, busy};
use super::{CleanRow, CleanState};
use crate::archive::failure::{Asked, Given};
use crate::archive::{self, ArchiveArgs};
use crate::calls;
use crate::clock;
use crate::config::ArchiveIdle;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::reclaim::users;
use crate::sweep::{self, SweepState};
use crate::units::Size;

/// The idle age after which `mxv clean --all` archives a workspace when
/// the config file sets no `archive_idle`: 14 days.
pub(crate) const DEFAULT_ARCHIVE_IDLE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

impl ArchiveArgs {
    /// Returns the arguments with which `mxv clean` archives the idle
    /// workspace `name`, or finishes the archive of `name` that stopped
    /// partway, without a question of its own, because the question of
    /// `mxv clean` or its `--yes` covered it. The docker volumes stay for
    /// the restore, as `mxv archive` keeps them by default, and the archive
    /// stops no unit: it refuses when one runs.
    pub(crate) fn idle(name: &str) -> Self {
        Self {
            delete_volumes: false,
            keeps_units: true,
            ..Self::unattended(name)
        }
    }
}

/// Which workspaces a run of `mxv clean` archives in its last pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Archiving {
    /// None, as `mxv clean --over-limit` archives none.
    Off,
    /// The idle ones, without the merged check, as `mxv reclaim --need
    /// disk` archives them.
    Idle,
    /// The merged ones, and then the idle ones, as `mxv clean --all` and
    /// `mxv clean NAME` archive them.
    MergedAndIdle,
}

/// Why the archive pass archives a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// Its change merged into these branches, so it is archived as
    /// `mxv sweep` archives it.
    Merged(String),
    /// Its checkouts are unchanged for `age`, which is longer than
    /// `after`, the `archive_idle`.
    Idle {
        /// How long its checkouts have been unchanged.
        age: Duration,
        /// The `archive_idle`.
        after: Duration,
    },
}

impl Why {
    /// Returns the arguments with which the pass archives the workspace
    /// `name` for this reason.
    fn args(&self, name: &str) -> ArchiveArgs {
        match self {
            Self::Merged(_) => ArchiveArgs::unattended(name),
            Self::Idle { .. } => ArchiveArgs::idle(name),
        }
    }

    /// Returns the first half of a row's reason, such as `idle for 21d`.
    fn short(&self) -> String {
        match self {
            Self::Merged(bases) => format!("its branch merged into {bases}"),
            Self::Idle { age, .. } => format!("idle for {}", Age::compact(*age)),
        }
    }
}

/// Prints the reason of a row that the pass archives, such as `idle for
/// 21d, longer than archive_idle (14d); volumes are kept`.
impl fmt::Display for Why {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Merged(_) => write!(
                formatter,
                "{}; volumes are deleted, as mxv sweep does",
                self.short()
            ),
            Self::Idle { after, .. } => write!(
                formatter,
                "{}, longer than archive_idle ({}); volumes are kept",
                self.short(),
                Age::compact(*after)
            ),
        }
    }
}

/// What the archive pass plans: the workspaces it archives, by their
/// index among the measured entries, and the reason of each workspace it
/// would archive but keeps, such as a pinned one.
#[derive(Default)]
pub(super) struct Plan {
    /// Each workspace that the pass archives, with why, the merged ones
    /// first.
    pub(super) chosen: Vec<(usize, Why)>,
    /// The reason of each workspace that the pass keeps although it is
    /// idle for longer than `archive_idle`.
    pub(super) kept: BTreeMap<usize, String>,
}

impl Plan {
    /// Chooses the workspace of `candidate`, at `index`, for `why`, unless
    /// the archive's own plan refuses it, as `mxv archive --dry-run` would:
    /// then it keeps the workspace with the refusal. Returns whether it
    /// chose it.
    fn choose(
        &mut self,
        environment: &Environment,
        workspaces: &Workspaces<Git>,
        index: usize,
        candidate: &Candidate,
        why: Why,
    ) -> bool {
        match refusal(environment, workspaces, candidate, &why) {
            None => {
                self.chosen.push((index, why));
                true
            }
            Some(error) => {
                self.kept.insert(index, refuses(&why, candidate, &error));
                false
            }
        }
    }

    /// Returns why the pass archives the workspace at `index`, or `None`
    /// when it keeps it.
    pub(super) fn why(&self, index: usize) -> Option<&Why> {
        self.chosen
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, why)| why)
    }
}

/// What [`mod@plan`] needs to know besides the workspaces.
pub(super) struct Ask<'a> {
    /// Which workspaces the run archives.
    pub(super) archiving: Archiving,
    /// The `archive_idle`, or `None` when the config file turns the idle
    /// archive off.
    pub(super) after: Option<Duration>,
    /// The time that the run measured the workspaces at.
    pub(super) now: SystemTime,
    /// The bytes that a disk need still lacks after the earlier passes, or
    /// `None` for a run without a need.
    pub(super) need: Option<u64>,
    /// The indexes of the workspaces that the disposable pass cleans.
    pub(super) picked: &'a [usize],
}

/// Returns the `archive_idle` of the config file's `setting`, or `None`
/// when it turns the idle archive off.
pub(super) const fn after(setting: Option<ArchiveIdle>) -> Option<Duration> {
    match setting {
        None => Some(DEFAULT_ARCHIVE_IDLE),
        Some(ArchiveIdle::Off) => None,
        Some(ArchiveIdle::After(after)) => Some(after),
    }
}

/// Returns why the archive of the workspace of `candidate` for `why`
/// refuses, from the dry-run plan and the refusals of
/// [`Asked::admitted`] that its real run makes, or `None` when
/// the archive would go ahead.
fn refusal(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    why: &Why,
) -> Option<String> {
    let name = &candidate.workspace.name;
    let args = why.args(name.as_str());
    let refused = (|| -> Result<ArchivePlanned, crumbkit::Error> {
        let records = archive::archives(environment)?;
        let options = archive::options(environment, name, args.force)?;
        let planned = workspaces
            .plan_archive(&records, name, options, Mode::DryRun)
            .map_err(MxvFailure::from)?;
        let given = Given::archive(&args, true);
        Asked::new(environment, name, given).admitted(planned, &args)
    })();
    refused.err().map(|error| error.to_string())
}

/// Returns the reason of the row of a workspace that the pass would
/// archive for `why` but keeps, because its archive refuses with `error`.
fn refuses(why: &Why, candidate: &Candidate, error: &str) -> String {
    format!(
        "{}, but the archive refuses: {error}; {} says what an archive of it does, or what stops it",
        why.short(),
        calls::ticked(&calls::dry_run(calls::archive(
            candidate.workspace.name.as_str()
        )))
    )
}

/// Returns the names of the branches that the checkouts of `candidate`
/// started from, such as `main`.
fn bases(candidate: &Candidate) -> String {
    let mut names: Vec<&str> = candidate
        .workspace
        .checkouts
        .iter()
        .map(|checkout| {
            checkout
                .base
                .strip_prefix("refs/remotes/origin/")
                .unwrap_or(&checkout.base)
        })
        .collect();
    names.dedup();
    names.join(" and ")
}

/// Plans the archive pass over the measured `entries`. Without a need it
/// archives every merged workspace and every idle one; with a need it
/// archives only idle ones, those unchanged longest first, until their
/// bytes cover the need.
pub(super) fn plan(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    entries: &[Result<Candidate, MxvFailure>],
    ask: &Ask<'_>,
) -> Plan {
    let mut plan = Plan::default();
    if ask.archiving == Archiving::Off {
        return plan;
    }
    let github = (ask.archiving == Archiving::MergedAndIdle)
        .then(|| GitHub::on_path(environment.caller().path_dirs()));
    let mut idle: Vec<(usize, &Candidate, Why)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Ok(candidate) = entry else {
            continue;
        };
        if candidate.workspace.state() != WorkspaceState::Live {
            continue;
        }
        // A workspace whose checkouts carry no time that mxv can read is
        // never archived for being idle, because nothing says how long it
        // has been idle.
        let age = candidate
            .modified
            .and_then(|modified| ask.now.duration_since(modified).ok());
        let idle_after = ask.after.filter(|after| {
            age.is_some()
                && busy(
                    &candidate.running,
                    &candidate.outside,
                    candidate.modified,
                    ask.now,
                    *after,
                )
                .is_none()
        });
        if candidate.workspace.pinned {
            if idle_after.is_some() {
                plan.kept.insert(
                    index,
                    "it is pinned, so mxv clean never archives it".to_owned(),
                );
            }
            continue;
        }
        if let Some(github) = &github
            && sweep::verdict(workspaces, github, &candidate.workspace) == Verdict::Merged
        {
            plan.choose(
                environment,
                workspaces,
                index,
                candidate,
                Why::Merged(bases(candidate)),
            );
            continue;
        }
        if let (Some(after), Some(age)) = (idle_after, age) {
            idle.push((index, candidate, Why::Idle { age, after }));
        }
    }
    let Some(need) = ask.need else {
        for (index, candidate, why) in idle {
            plan.choose(environment, workspaces, index, candidate, why);
        }
        return plan;
    };
    idle.sort_by_key(|(_, candidate, _)| candidate.modified);
    let mut left = need;
    for (index, candidate, why) in idle {
        if left == 0 {
            break;
        }
        let cleaned = if ask.picked.contains(&index) {
            candidate.disposable
        } else {
            0
        };
        if plan.choose(environment, workspaces, index, candidate, why) {
            left = left.saturating_sub(candidate.bytes.saturating_sub(cleaned));
        }
    }
    plan
}

/// Returns the part of the question of `mxv clean` that names the
/// workspaces that the archive pass archives.
pub(super) fn question(archived: &[(&Candidate, &Why)]) -> String {
    let names: Vec<String> = archived
        .iter()
        .map(|(candidate, why)| format!("{} ({why})", candidate.workspace.name))
        .collect();
    format!(
        "Archive {}? `mxv restore NAME` brings each one back.",
        names.join(", ")
    )
}

/// What the archive pass did with one workspace.
pub(super) enum Outcome {
    /// It archived the workspace, or would on a dry run.
    Archived(CleanRow),
    /// It kept the workspace, for this reason, which names the command
    /// that saves it.
    Kept(String),
}

/// Archives the workspace of `candidate` for `why`, or reports that it
/// would on a dry run. An idle workspace is checked again just before the
/// archive, and the archive itself checks under the workspace's lock that
/// no process outside phase works in it.
#[expect(
    clippy::too_many_arguments,
    reason = "the pass needs the run, the workspaces and the proxy of its caller"
)]
pub(super) fn archive(
    output: &mut Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    why: &Why,
    planned: bool,
    now: SystemTime,
    served: &mut Served,
) -> Outcome {
    let name = candidate.workspace.name.as_str();
    if planned {
        let mut row = candidate.row(CleanState::WouldArchive, Some(why.to_string()), now);
        row.freed = Size(candidate.bytes);
        return Outcome::Archived(row);
    }
    if let Why::Idle { after, .. } = why {
        match recheck(environment, workspaces, candidate, *after) {
            Ok(None) => {}
            Ok(Some(reason)) => {
                return Outcome::Kept(format!(
                    "the workspace became busy before mxv archived it: {reason}"
                ));
            }
            Err(failure) => {
                return Outcome::Kept(format!(
                    "mxv could not check again that the workspace is idle: {failure}"
                ));
            }
        }
        pause(environment);
    }
    let args = why.args(name);
    match sweep::archive_one(
        output,
        environment,
        &candidate.workspace,
        candidate.bytes,
        &args,
        served,
    ) {
        Ok(swept) => {
            let reason = swept.reason.unwrap_or_else(|| why.to_string());
            let mut row = candidate.row(CleanState::Archived, Some(reason), now);
            row.freed = match swept.state {
                SweepState::AlreadyArchived => Size(0),
                SweepState::Archived | SweepState::WouldArchive | SweepState::Kept => swept.freed,
            };
            Outcome::Archived(row)
        }
        Err(error) => Outcome::Kept(refuses(why, candidate, &error.to_string())),
    }
}

/// Waits, in a debug build whose environment sets `MXV_TEST_ARCHIVE_PAUSE`
/// to a directory, until a test writes `release` there: mxv writes
/// `paused` first, so the test can start a unit after the recheck and
/// before the archive. It waits a minute at most.
fn pause(environment: &Environment) {
    let Some(directory) = environment.test_archive_pause() else {
        return;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "only the tests set the variable, to hold mxv between the recheck and the archive"
    )]
    {
        let _ = std::fs::write(directory.join("paused"), "");
        for _ in 0..600 {
            if directory.join("release").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Measures the workspace of `candidate` again and returns why it is no
/// longer idle for `after`, or `None` when it still is.
fn recheck(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    after: Duration,
) -> Result<Option<String>, MxvFailure> {
    let workspace = &candidate.workspace;
    let usage = workspaces.disk_usage(workspace)?;
    let running = processes::running(environment, workspace)?;
    let table = multiverse::process_table()?;
    let outside = users(&table, &workspace.path, &[], std::process::id());
    Ok(busy(
        &running,
        &outside,
        usage.modified,
        clock::wall_now(),
        after,
    ))
}

/// The rows of a run, counted for its summary.
#[derive(Default)]
pub(super) struct Tally {
    /// The bytes that the cleaned workspaces freed.
    cleaned: u64,
    /// The archived workspaces.
    archived: usize,
    /// The bytes that they freed.
    archived_bytes: u64,
}

impl Tally {
    /// Counts `row`.
    pub(super) fn count(&mut self, row: &CleanRow) {
        match row.state {
            CleanState::Cleaned | CleanState::WouldClean => {
                self.cleaned = self.cleaned.saturating_add(row.freed.0);
            }
            CleanState::Archived | CleanState::WouldArchive => {
                self.archived += 1;
                self.archived_bytes = self.archived_bytes.saturating_add(row.freed.0);
            }
            CleanState::Finished | CleanState::WouldFinish | CleanState::Kept => {}
        }
    }

    /// Returns the note of a run that freed `derived` bytes of derived
    /// state in its repair pass, with the lines of `repairs` about what
    /// waits on a person.
    pub(super) fn summary(&self, derived: u64, lines: &[String], planned: bool) -> String {
        let mut parts = Vec::new();
        if self.cleaned > 0 {
            parts.push(format!("{} of disposable directories", Size(self.cleaned)));
        }
        if self.archived > 0 {
            parts.push(format!(
                "{} by archiving {}",
                Size(self.archived_bytes),
                super::workspaces_text(self.archived)
            ));
        }
        if derived > 0 {
            parts.push(format!(
                "{} of run files and logs that no record names",
                Size(derived)
            ));
        }
        let total = self
            .cleaned
            .saturating_add(self.archived_bytes)
            .saturating_add(derived);
        let frees = if planned { "would free" } else { "freed" };
        let mut text = format!("mxv {frees} {}", Size(total));
        match parts.as_slice() {
            [] => text.push('.'),
            [one] => text.push_str(&format!(": {one}.")),
            [first @ .., last] => {
                text.push_str(&format!(": {} and {last}.", first.join(", ")));
            }
        }
        for line in lines {
            text.push('\n');
            text.push_str(line);
        }
        text
    }
}
