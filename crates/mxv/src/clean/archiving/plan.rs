//! The plan of the idle-archive pass used by `mxv reclaim --need disk=<SIZE>`.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime};

use crumbkit::Age;
use multiverse::{ArchivePlanned, Git, Mode, WorkspaceState, Workspaces};

use crate::archive::failure::{Asked, Given};
use crate::archive::{self, ArchiveArgs};
use crate::calls;
use crate::clean::candidate::{Candidate, busy};
use crate::config::ArchiveIdle;
use crate::environment::Environment;
use crate::failures::MxvFailure;

/// The idle age after which `mxv reclaim --need disk` archives a workspace
/// when the config file sets no `archive_idle`: 14 days.
const DEFAULT_ARCHIVE_IDLE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Why `mxv reclaim --need disk` archives an idle workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::clean) struct IdleReason {
    /// How long its checkouts have been unchanged.
    pub(super) age: Duration,
    /// The `archive_idle` threshold.
    pub(super) after: Duration,
}

impl IdleReason {
    /// Returns the first half of a row's reason, such as `idle for 21d`.
    fn short(self) -> String {
        format!("idle for {}", Age::compact(self.age))
    }
}

impl fmt::Display for IdleReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}, longer than archive_idle ({})",
            self.short(),
            Age::compact(self.after)
        )
    }
}

/// What the idle-archive pass plans: the workspaces it archives, by their
/// index among the measured entries, and the reason of each workspace it
/// would archive but keeps.
#[derive(Default)]
pub(in crate::clean) struct Plan {
    /// Each workspace that the pass archives, with why.
    pub(in crate::clean) chosen: Vec<(usize, IdleReason)>,
    /// The reason of each workspace that the pass keeps although it is idle.
    pub(in crate::clean) kept: BTreeMap<usize, String>,
}

impl Plan {
    /// Chooses the workspace of `candidate`, at `index`, for `why`, unless
    /// the archive's own plan refuses it.
    fn choose(
        &mut self,
        environment: &Environment,
        workspaces: &Workspaces<Git>,
        index: usize,
        candidate: &Candidate,
        why: IdleReason,
    ) -> bool {
        match refusal(environment, workspaces, candidate) {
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

    /// Returns why the pass archives the workspace at `index`, or `None`.
    pub(in crate::clean) fn why(&self, index: usize) -> Option<&IdleReason> {
        self.chosen
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, why)| why)
    }
}

/// Inputs to [`plan`].
pub(in crate::clean) struct Ask<'a> {
    /// Whether the pass is enabled.
    pub(in crate::clean) enabled: bool,
    /// The `archive_idle`, or `None` when disabled in config.
    pub(in crate::clean) after: Option<Duration>,
    /// The time that the run measured the workspaces at.
    pub(in crate::clean) now: SystemTime,
    /// The bytes that a disk need still lacks after the earlier passes.
    pub(in crate::clean) need: Option<u64>,
    /// The indexes of the workspaces that the disposable pass cleans.
    pub(in crate::clean) picked: &'a [usize],
}

/// Returns the `archive_idle` of the config file's `setting`, or `None`
/// when it turns idle archiving off.
pub(in crate::clean) const fn after(setting: Option<ArchiveIdle>) -> Option<Duration> {
    match setting {
        None => Some(DEFAULT_ARCHIVE_IDLE),
        Some(ArchiveIdle::Off) => None,
        Some(ArchiveIdle::After(after)) => Some(after),
    }
}

/// Returns why the archive of `candidate` refuses, or `None` when it would go ahead.
fn refusal(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
) -> Option<String> {
    let name = &candidate.workspace.name;
    let args = ArchiveArgs::idle(name.as_str());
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

/// Returns the reason of a workspace kept because its archive refuses.
pub(super) fn refuses(why: &IdleReason, candidate: &Candidate, error: &str) -> String {
    format!(
        "{}, but the archive refuses: {}. {} says what an archive of it does, or what stops it",
        why.short(),
        one_line(error),
        calls::ticked(&calls::dry_run(calls::archive(
            candidate.workspace.name.as_str()
        )))
    )
}

/// Returns the lines of `error` as one line without a trailing full stop.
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

/// Plans idle archiving for `mxv reclaim --need disk=<SIZE>`, picking idle
/// workspaces unchanged longest first until `need` is covered.
pub(in crate::clean) fn plan(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    entries: &[Result<Candidate, MxvFailure>],
    ask: &Ask<'_>,
) -> Plan {
    let mut plan = Plan::default();
    if !ask.enabled {
        return plan;
    }
    let Some(need) = ask.need else {
        return plan;
    };
    let mut idle: Vec<(usize, &Candidate, IdleReason)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Ok(candidate) = entry else {
            continue;
        };
        if candidate.workspace.state() != WorkspaceState::Live {
            continue;
        }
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
                    "it is pinned, so mxv reclaim never archives it".to_owned(),
                );
            }
            continue;
        }
        if let (Some(after), Some(age)) = (idle_after, age) {
            idle.push((index, candidate, IdleReason { age, after }));
        }
    }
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
