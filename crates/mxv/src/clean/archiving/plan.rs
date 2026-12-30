//! The plan of the archive pass: which workspaces a clean archives, why it
//! archives each one, and why it keeps one that it would archive.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime};

use crumbkit::Age;
use multiverse::{
    ArchivePlanned, Git, GitHub, MergeTips, Mode, Workspace, WorkspaceState, Workspaces,
};

use crate::archive::failure::{Asked, Given};
use crate::archive::{self, ArchiveArgs};
use crate::calls;
use crate::clean::candidate::{Candidate, busy};
use crate::config::ArchiveIdle;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::sweep::{self, Decision};

/// The idle age after which `mxv clean --all` archives a workspace when
/// the config file sets no `archive_idle`: 14 days.
pub(crate) const DEFAULT_ARCHIVE_IDLE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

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
pub(in crate::clean) enum Why {
    /// Its change merged into these branches, so it is archived as
    /// `mxv sweep` archives it while it still holds the tips.
    Merged(String, MergeTips),
    /// Its checkouts are unchanged for `age`, which is longer than
    /// `after`, the `archive_idle`.
    Idle {
        /// How long its checkouts have been unchanged.
        age: Duration,
        /// The `archive_idle`.
        after: Duration,
        /// Whether `mxv reclaim` archives it, whose run no person confirms.
        reclaim: bool,
    },
}

impl Why {
    /// Returns the arguments with which the pass archives the workspace
    /// `name` for this reason.
    pub(super) fn args(&self, name: &str) -> ArchiveArgs {
        match self {
            Self::Merged(..) => ArchiveArgs::unattended(name),
            Self::Idle { reclaim, .. } => ArchiveArgs::idle(name, *reclaim),
        }
    }

    /// Returns what the workspace held when the check that found it merged
    /// began, or `None` for an idle workspace.
    pub(super) const fn tips(&self) -> Option<&MergeTips> {
        match self {
            Self::Merged(_, tips) => Some(tips),
            Self::Idle { .. } => None,
        }
    }

    /// Returns the first half of a row's reason, such as `idle for 21d`.
    fn short(&self) -> String {
        match self {
            Self::Merged(bases, _) => format!("its branch merged into {bases}"),
            Self::Idle { age, .. } => format!("idle for {}", Age::compact(*age)),
        }
    }
}

/// Prints the reason of a row that the pass archives, such as `idle for
/// 21d, longer than archive_idle (14d); volumes are kept`.
impl fmt::Display for Why {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Merged(..) => write!(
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
/// would archive but keeps, such as a pinned one, or could not check.
#[derive(Default)]
pub(in crate::clean) struct Plan {
    /// Each workspace that the pass archives, with why, the merged ones
    /// first.
    pub(in crate::clean) chosen: Vec<(usize, Why)>,
    /// The reason of each workspace that the pass keeps although it is
    /// merged or idle for longer than `archive_idle`, or whose merged check
    /// failed.
    pub(in crate::clean) kept: BTreeMap<usize, String>,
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

    /// Keeps each workspace of `unchecked` with the reason why its merged
    /// check failed, unless the pass archives it for being idle or its
    /// archive refused, which says more.
    fn keep_unchecked(&mut self, unchecked: Vec<(usize, String)>) {
        for (index, reason) in unchecked {
            if self.why(index).is_none() {
                self.kept.entry(index).or_insert(reason);
            }
        }
    }

    /// Returns why the pass archives the workspace at `index`, or `None`
    /// when it keeps it.
    pub(in crate::clean) fn why(&self, index: usize) -> Option<&Why> {
        self.chosen
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, why)| why)
    }
}

/// What [`plan`] needs to know besides the workspaces.
pub(in crate::clean) struct Ask<'a> {
    /// Which workspaces the run archives.
    pub(in crate::clean) archiving: Archiving,
    /// The `archive_idle`, or `None` when the config file turns the idle
    /// archive off.
    pub(in crate::clean) after: Option<Duration>,
    /// The time that the run measured the workspaces at.
    pub(in crate::clean) now: SystemTime,
    /// The bytes that a disk need still lacks after the earlier passes, or
    /// `None` for a run without a need.
    pub(in crate::clean) need: Option<u64>,
    /// The indexes of the workspaces that the disposable pass cleans.
    pub(in crate::clean) picked: &'a [usize],
}

/// Returns the `archive_idle` of the config file's `setting`, or `None`
/// when it turns the idle archive off.
pub(in crate::clean) const fn after(setting: Option<ArchiveIdle>) -> Option<Duration> {
    match setting {
        None => Some(DEFAULT_ARCHIVE_IDLE),
        Some(ArchiveIdle::Off) => None,
        Some(ArchiveIdle::After(after)) => Some(after),
    }
}

/// Returns why the archive of the workspace of `candidate` for `why`
/// refuses, from the dry-run plan with the options of its real run and the
/// check for a process outside phase, or `None` when the archive would go
/// ahead. As in the archive, the shell that started this command does not
/// count, and a workspace whose units run is not checked, because the archive
/// checks it once it has stopped them.
fn refusal(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    why: &Why,
) -> Option<String> {
    let name = &candidate.workspace.name;
    let args = why.args(name.as_str());
    let given = Given::archive(&args, true);
    let planned = (|| -> Result<ArchivePlanned, crumbkit::Error> {
        let records = archive::archives(environment)?;
        let options = archive::options(environment, name, &args)?;
        let planned = workspaces
            .plan_archive(&records, name, options, Mode::DryRun)
            .map_err(MxvFailure::from)?;
        if matches!(planned, ArchivePlanned::Ready(_)) && candidate.running.is_empty() {
            archive::refuse_outsider(&candidate.workspace, given)?;
        }
        Ok(planned)
    })();
    match planned {
        Ok(ArchivePlanned::Refused(refusal)) => Some(
            Asked::new(environment, name, given)
                .refused(refusal)
                .to_string(),
        ),
        Ok(_) => None,
        Err(error) => Some(error.to_string()),
    }
}

/// Returns the reason of the row of a workspace that the pass would
/// archive for `why` but keeps, because its archive refuses with `error`.
pub(super) fn refuses(why: &Why, candidate: &Candidate, error: &str) -> String {
    format!(
        "{}, but the archive refuses: {}. {} says what an archive of it does, or what stops it",
        why.short(),
        one_line(error),
        calls::ticked(&calls::dry_run(calls::archive(
            candidate.workspace.name.as_str()
        )))
    )
}

/// Returns the lines of the refusal `error` as one line without a full stop
/// at its end. The items of its list follow each other after a semicolon, and
/// a line that is no item starts a sentence.
fn one_line(error: &str) -> String {
    let mut line = String::new();
    for part in error.lines() {
        let (text, joint) = match part.strip_prefix("- ") {
            Some(item) => (item, "; "),
            None => (part, ". "),
        };
        if line.ends_with(':') {
            line.push(' ');
        } else if !line.is_empty() {
            line.push_str(joint);
        }
        line.push_str(text.strip_suffix('.').unwrap_or(text));
    }
    line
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

/// Returns what `verdict` says of each live workspace of `entries` that is not
/// pinned, by its index.
fn verdicts(
    entries: &[Result<Candidate, MxvFailure>],
    verdict: impl Fn(&Workspace) -> Decision + Sync,
) -> BTreeMap<usize, Decision> {
    let asked = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| Some((index, &entry.as_ref().ok()?.workspace)))
        .filter(|(_, workspace)| workspace.state() == WorkspaceState::Live && !workspace.pinned)
        .collect();
    sweep::judged(asked, |(_, workspace)| workspace, verdict)
        .into_iter()
        .map(|((index, _), verdict)| (index, verdict))
        .collect()
}

/// Plans the archive pass over the measured `entries`. Without a need it
/// archives every merged workspace and every idle one; with a need it
/// archives only idle ones, those unchanged longest first, until their
/// bytes cover the need.
pub(in crate::clean) fn plan(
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
    let mut verdicts = github.map_or_else(BTreeMap::new, |github| {
        verdicts(entries, |workspace| {
            sweep::verdict(workspaces, &github, workspace)
        })
    });
    let mut idle: Vec<(usize, &Candidate, Why)> = Vec::new();
    let mut unchecked: Vec<(usize, String)> = Vec::new();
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
        match verdicts.remove(&index) {
            Some(Decision::Merged(tips)) => {
                let why = Why::Merged(bases(candidate), tips);
                plan.choose(environment, workspaces, index, candidate, why);
                continue;
            }
            Some(Decision::Unchecked(reason)) => unchecked.push((index, reason)),
            Some(Decision::Kept(_)) | None => {}
        }
        if let (Some(after), Some(age)) = (idle_after, age) {
            idle.push((
                index,
                candidate,
                Why::Idle {
                    age,
                    after,
                    reclaim: ask.archiving == Archiving::Idle,
                },
            ));
        }
    }
    let Some(need) = ask.need else {
        for (index, candidate, why) in idle {
            plan.choose(environment, workspaces, index, candidate, why);
        }
        plan.keep_unchecked(unchecked);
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
