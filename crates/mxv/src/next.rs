//! The next steps of a listing: of `mxv list`, `status`, `sweep` and `proxy
//! status`.
//!
//! Each step is a [`Recovery`], as the steps of a failure are, so the check
//! that an agent can run each step without losing work reads both. crumbkit's
//! [`Step`] has no kind for a person's step, so the sentence of one says it.
//! A step stands only where mxv has read the state that makes it work.

use std::path::PathBuf;

use crumbkit::{Call, Listing, Recovery, Row, Step, Then};
use multiverse::health::{self, Broken, Problem, Repair};
use multiverse::{Archive, ArchiveRecords, Git, Records, Workspace, in_quotes};

use crate::archive::failure::{abandoned, lost_holders, put_back, repaired};
use crate::caller::CONTAINER_GOES;
use crate::calls;
use crate::environment::Environment;
use crate::failures::RemoveFlags;
use crate::failures::steps::Steps;
use crate::question::seen;

#[cfg(test)]
pub(crate) mod tests;

/// A next step of a listing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Next {
    /// What the step is about, as a sentence without its full stop.
    pub(crate) about: String,
    /// The step.
    pub(crate) step: Recovery,
}

impl Next {
    /// Returns the step `step` about `about`.
    pub(crate) fn new(about: impl Into<String>, step: Recovery) -> Self {
        Self {
            about: about.into(),
            step,
        }
    }

    /// Returns the step as crumbkit prints it.
    fn printed(self) -> Step {
        let Self { about, step } = self;
        let (sentence, call) = match step {
            Recovery::Run(call) => (format!("{about}."), Some(call)),
            Recovery::After {
                repair,
                then: Then::Run(call),
            } => (format!("{about}: {repair}."), Some(call)),
            Recovery::After {
                repair,
                then: Then::Terminal(call),
            } => (
                format!("{about}: let a person at a terminal take this step, and {repair}."),
                Some(call),
            ),
            Recovery::Hint(text) => (format!("{about}: {text}."), None),
            // No listing has another kind of step, and the tests of the
            // steps fail on one.
            Recovery::Retry
            | Recovery::Terminal(_)
            | Recovery::Program { .. }
            | Recovery::None { .. }
            | Recovery::After { .. }
            | _ => (format!("{about}."), None),
        };
        let step = Step::new(sentence);
        match call {
            Some(call) => step.call(call),
            None => step,
        }
    }
}

/// Returns `listing` with `steps` after its own, each one once.
pub(crate) fn with<R: Row, S>(listing: Listing<R, S>, steps: Vec<Next>) -> Listing<R, S> {
    let mut seen: Vec<Next> = Vec::new();
    for step in steps {
        if !seen.contains(&step) {
            seen.push(step);
        }
    }
    seen.into_iter()
        .map(Next::printed)
        .fold(listing, Listing::step)
}

/// Returns the steps of `broken`, whose archive record is one of `archives`,
/// when it has one.
pub(crate) fn of_broken(broken: &Broken, archives: &[Archive]) -> Vec<Next> {
    // The two records of a stopped rename have the repair of the older name.
    let name = match &broken.repair {
        Some(Repair::Archive(name) | Repair::Remove(name) | Repair::Repair(name)) => name.as_str(),
        Some(Repair::MoveAside(_)) | None => &broken.name,
    };
    let archive = archives
        .iter()
        .find(|archive| archive.name.as_str() == name);
    of_problem(
        name,
        &broken.problem,
        broken.repair.as_ref(),
        &archive.map(lost_holders).unwrap_or_default(),
        archive.is_some_and(Archive::counts_as_retired),
    )
}

/// Returns the steps of `problem` of the records of `name`, whose repair is
/// `repair`. The repositories and mirrors `lost` held a pin of its archive and
/// are not there, and `retired` says that the archive counts as retired.
fn of_problem(
    name: &str,
    problem: &Problem,
    repair: Option<&Repair>,
    lost: &[PathBuf],
    retired: bool,
) -> Vec<Next> {
    let finish = || Recovery::Run(calls::archive(name));
    let moved = || Recovery::Run(calls::repair(name));
    let (about, steps): (String, Steps) = match problem {
        Problem::Unreadable { .. } => {
            let Some(Repair::MoveAside(path)) = repair else {
                return Vec::new();
            };
            (
                format!("mxv cannot read the record {}", in_quotes(name)),
                Recovery::hint(format!(
                    "move {} aside by hand, because mxv changes no record that it cannot read",
                    seen(path)
                ))
                .into(),
            )
        }
        Problem::ArchiveUnfinished => (
            format!("The archive of {name} stopped before it finished, and the command finishes it"),
            finish().into(),
        ),
        Problem::ArchiveNotStarted => {
            let mut give_up = abandoned(name);
            if let Recovery::Run(look) = give_up.recovery {
                give_up.recovery = look_first(look);
            }
            return std::iter::once(Next::new(
                format!(
                    "The archive of {name} stopped before it deleted any checkout, and the command carries it on"
                ),
                finish(),
            ))
            .chain(each(
                &format!("A person can also give the archive of {name} up"),
                give_up,
            ))
            .collect();
        }
        Problem::ArchiveWorkspaceRemoved => (
            format!(
                "The archive of {name} stopped before it finished, and its workspace was removed, so a repair moves it aside and deletes nothing, and no restore then brings it back"
            ),
            moved().into(),
        ),
        Problem::ArchivePinsGone if lost.is_empty() => (
            format!(
                "The archive of {name} stopped before it finished, and its pins are gone, so a repair moves it aside and deletes nothing, and no restore then brings it back"
            ),
            moved().into(),
        ),
        Problem::ArchivePinsGone => (
            format!("The archive of {name} stopped before it finished, and its pins are gone"),
            Steps::from(Recovery::after(
                put_back(lost),
                Then::Run(calls::archive(name)),
            ))
            .or(Recovery::after(
                "when that is gone for good, give the archive up, because the command moves it aside and no restore brings it back",
                Then::Run(calls::repair(name)),
            )),
        ),
        Problem::ArchiveBesideNewerWorkspace if retired => (
            format!(
                "The older archive of {name} has not finished; a repair finishes it under a dated name, or moves it aside when one of its pins is gone"
            ),
            repaired(name, lost).into(),
        ),
        Problem::ArchiveBesideNewerWorkspace => (
            format!(
                "The older archive of {name} stopped before it retired every checkout, so a repair moves it aside and deletes nothing"
            ),
            moved().into(),
        ),
        Problem::RenameUnfinished => (
            format!(
                "mxv stopped while it moved the archive of {name} to its dated name; a repair finishes the move, and then the archive"
            ),
            repaired(name, lost).into(),
        ),
        Problem::RestoreUnfinished => (
            format!("A restore rebuilt the workspace {name} and stopped before it deleted the archive"),
            looked(
                calls::repair(name),
                "check that the workspace holds every commit and file that you need, because the command deletes the archive that the workspace was restored from, with its pins and its copies of the workspace's files",
            ),
        ),
        Problem::RestoreStopped => (
            format!("The restore of {name} stopped before it finished"),
            looked(
                calls::repair(name),
                "check that you need nothing that it left, because the command deletes the workspace's directory with everything in it, files that you changed and commits that you made there since included, and each branch that the restore made; the archive stays whole",
            ),
        ),
        Problem::CheckoutsGone => (
            format!("Every checkout directory of the workspace {name} is gone"),
            looked(
                calls::remove(name),
                &format!(
                    "put the directories back when you still have them, because the command deletes {}",
                    RemoveFlags::default().goes()
                ),
            ),
        ),
        Problem::CreateUnfinished => (
            format!("mxv new did not finish the workspace {name}, and the command removes it"),
            Recovery::Run(calls::remove(name)).into(),
        ),
    };
    each(&about, steps)
}

/// Returns each of `steps` as a step about `about`.
fn each(about: &str, steps: Steps) -> Vec<Next> {
    std::iter::once(steps.recovery)
        .chain(steps.alternatives)
        .map(|step| Next::new(about, step))
        .collect()
}

/// Returns the dry run of `call`, and then `call` for a person after `check`,
/// which says what the command deletes.
fn looked(call: Call, check: &str) -> Steps {
    Steps::from(look_first(calls::dry_run(call.clone())))
        .or(Recovery::after(check, Then::Terminal(call)))
}

/// Returns the step `look`, a dry run before a person's step.
fn look_first(look: Call) -> Recovery {
    Recovery::after("look at what goes first", Then::Run(look))
}

/// Returns the steps of the status of `workspace`: those that `mxv list` gives
/// for its records when they are broken, or else the command that starts the
/// units that `mxv reclaim` stopped, once the manifest is `usable`.
pub(crate) fn of_workspace(
    environment: &Environment,
    workspace: &Workspace,
    usable: bool,
) -> Vec<Next> {
    // A status reads what it can, so archives that cannot be listed add no
    // step.
    let mut archives = crate::archive::archives(environment)
        .and_then(|archives| Ok(archives.list()?))
        .unwrap_or_default();
    let mut records = Records::default();
    records.workspaces.push(workspace.clone());
    let own = |archives: &ArchiveRecords| {
        let mut all = archives.archives.iter();
        let own = all.find(|archive| archive.name == workspace.name);
        own.map(|archive| archive.id.clone())
    };
    // The archive of the name, and the other record of a stopped rename.
    let own = own(&archives);
    archives
        .archives
        .retain(|archive| Some(&archive.id) == own.as_ref());
    let broken = health::classify(&Git, &records, &archives).workspaces;
    let steps: Vec<Next> = broken
        .iter()
        .flat_map(|broken| of_broken(broken, &archives.archives))
        .collect();
    if steps.is_empty() && workspace.reclaimed.is_some() {
        return vec![reclaimed(workspace.name.as_str(), usable)];
    }
    steps
}

/// Returns the step that starts the units of the workspace `name` that `mxv
/// reclaim` stopped, once its manifest is `usable`.
fn reclaimed(name: &str, usable: bool) -> Next {
    let first = if usable {
        ""
    } else {
        "make the workspace's manifest one that mxv can use, and then "
    };
    Next::new(
        format!("mxv reclaim stopped units of the workspace {name}"),
        Recovery::after(
            format!("{first}start them again; {CONTAINER_GOES}"),
            Then::Run(Call::new(&["up"]).value("workspace", name)),
        ),
    )
}

/// Returns the step that reads the log of the unit `unit`, which ended with a
/// problem in the workspace `workspace`.
pub(crate) fn of_ended(workspace: &str, unit: &str) -> Next {
    Next::new(
        format!("Read the log of {unit}"),
        Recovery::Run(
            Call::new(&["logs"])
                .value("workspace", workspace)
                .value("process", unit),
        ),
    )
}

/// Returns the step of an empty list, which makes a workspace.
pub(crate) fn of_empty() -> Next {
    Next::new(
        "Make a workspace of a repository",
        Recovery::Run(Call::new(&["new"]).arg("name").arg("repo").flag("no_sweep")),
    )
}
