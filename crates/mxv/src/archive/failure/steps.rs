//! The next steps of each [`ArchiveFailure`]. The modules below hold those
//! of a refused restore and of a checkout that cannot be archived.
//!
//! The first step loses nothing. A step that can lose work, such as one
//! with `--force`, the removal of an archive, or a restore that deletes an
//! archive which the caller has not seen, comes after it and names what
//! goes. A person takes it in a terminal, without `--yes` also when the
//! caller gave the flag, because that yes answered another question.

use std::path::PathBuf;

use crumbkit::{Call, Recovery, Then};
use multiverse::in_quotes;

use super::{ArchiveFailure, Finisher, Given, Holder};
use crate::caller::expiry_goes;
use crate::failures::steps::{Steps, retry_after};
use crate::question::seen;

mod restoring;
mod unkeepable;

pub(crate) use restoring::restore_changed;
use restoring::restore_steps;
use unkeepable::{new_mirror, unkeepable, unusable};

/// What the removal of an archive deletes.
pub(crate) const ARCHIVE_GOES: &str = "the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain";

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &ArchiveFailure) -> Steps {
    match failure {
        ArchiveFailure::NotFound { .. } => Recovery::Run(Call::new(&["list"])).into(),
        ArchiveFailure::RestoreNotFound { .. } => {
            Recovery::Run(crate::calls::list_archived()).into()
        }
        ArchiveFailure::NameTaken { name, holder } => name_taken(name, holder),
        ArchiveFailure::SourceChanged { name, given, .. } => {
            again("look at what changed", *given, &archive(name))
        }
        ArchiveFailure::MirrorMissing {
            name,
            mirror,
            repo,
            given,
            ..
        } => again(
            format!("put the mirror {} back as it was", in_quotes(mirror)),
            *given,
            &archive(name),
        )
        .or(new_mirror(repo.as_deref())),
        ArchiveFailure::Unkeepable {
            name,
            manifest,
            given,
            ..
        } => unkeepable(name, manifest, *given),
        ArchiveFailure::InUse { name, given, .. } => again(
            "stop that process or move it out of the workspace",
            *given,
            &archive(name),
        ),
        ArchiveFailure::Unusable {
            name,
            folder,
            repairs,
            given,
            ..
        } => unusable(name, folder, repairs, *given),
        ArchiveFailure::Unfinished {
            name,
            finisher,
            lost,
        }
        | ArchiveFailure::RestoreUnfinished {
            name,
            finisher,
            lost,
        } => match finisher {
            Finisher::Archive => {
                Recovery::Run(Call::new(&["archive"]).value("workspace", name)).into()
            }
            Finisher::Repair => repaired(name, lost).into(),
            Finisher::Abandon => abandoned(name),
        },
        ArchiveFailure::PinsGone { name, lost, given } => {
            if lost.is_empty() {
                return Recovery::Run(repair(name)).into();
            }
            again(put_back(lost), *given, &archive(name)).or(after(
                "when it is gone for good, give the archive up, because the command moves it aside and no restore brings it back",
                repair(name),
            ))
        }
        ArchiveFailure::WorkspaceRemoved { name }
        | ArchiveFailure::RenameUnfinished { name, .. } => Recovery::Run(repair(name)).into(),
        ArchiveFailure::RecordTooLarge {
            name,
            largest,
            given,
            ..
        } => {
            let most = largest.as_ref().map_or_else(String::new, |largest| {
                format!(", most of which are in {},", in_quotes(largest))
            });
            again(
                format!("move some of the workspace's extra or ignored files{most} out of it"),
                *given,
                &archive(name),
            )
        }
        ArchiveFailure::VolumesInUse {
            name,
            workspace,
            given,
        } => {
            let given = Given {
                delete_volumes: false,
                ..*given
            };
            let look = Steps::from(Recovery::Run(given.checking().call(&removal(name))));
            if given.dry_run {
                return look;
            }
            look.or(Recovery::after(
                format!(
                    "check that you need nothing that the archive holds, because the command deletes {ARCHIVE_GOES}; the docker volumes stay with the workspace {workspace}"
                ),
                given.lossy(&removal(name)),
            ))
        }
        ArchiveFailure::Changed { name, given } => {
            let volumes = if given.delete_volumes {
                ", and its docker volumes with the data in them"
            } else {
                ""
            };
            after_a_look(
                "look at the archive that has the name now",
                &format!("{ARCHIVE_GOES}{volumes}"),
                *given,
                &removal(name),
            )
        }
        ArchiveFailure::ExpiryChanged { name } => after_a_look(
            "look at the archive that has the name now",
            &expiry_goes(),
            Given::default(),
            &["clean", "--expire", name],
        ),
        ArchiveFailure::WorkspaceChanged { name, given } => again(
            "look at the workspace as it now stands",
            *given,
            &archive(name),
        ),
        ArchiveFailure::RestoreMirrorMissing { .. }
        | ArchiveFailure::RestoreNameTaken { .. }
        | ArchiveFailure::BranchMoved { .. }
        | ArchiveFailure::CommitMissing { .. }
        | ArchiveFailure::RootFileChanged { .. }
        | ArchiveFailure::IgnoredDamaged { .. }
        | ArchiveFailure::IgnoredTaken { .. }
        | ArchiveFailure::HostHookMissing { .. }
        | ArchiveFailure::RepositoryGone { .. }
        | ArchiveFailure::OriginRefused { .. } => restore_steps(failure),
    }
}

/// Returns the words of the archive of the workspace `name`.
const fn archive(name: &str) -> [&str; 3] {
    ["archive", "--workspace", name]
}

/// Returns the words of the restore of `name`.
const fn restore(name: &str) -> [&str; 2] {
    ["restore", name]
}

/// Returns the words of the removal of the archive `name`.
const fn removal(name: &str) -> [&str; 3] {
    ["remove", "--archived", name]
}

/// Returns the step that makes `repair` and then runs `call`.
fn after(repair: impl Into<String>, call: Call) -> Recovery {
    Recovery::after(repair, Then::Run(call))
}

/// Returns `mxv repair` of the records of `name`.
fn repair(name: &str) -> Call {
    Call::new(&["repair"]).value("name", name)
}

/// Returns the steps that make `repair` and then run the refused command,
/// `words` with the flags `given`. The same command again is the step when
/// it loses nothing. Otherwise its dry run is, and a person runs the command.
fn again(repair: impl Into<String>, given: Given, words: &[&str]) -> Steps {
    if given.loses() {
        after_a_look(repair, &goes(given, words), given, words)
    } else {
        retry_after(repair).into()
    }
}

/// Returns the dry run of the refused command, `words` with the flags
/// `given`, after `first`, and then the command for a person, which deletes
/// `goes`.
fn after_a_look(first: impl Into<String>, goes: &str, given: Given, words: &[&str]) -> Steps {
    Steps::from(after(first, given.checking().call(words))).or(Recovery::after(
        format!("then check that you can do without what goes, because the command deletes {goes}"),
        given.lossy(words),
    ))
}

/// Returns what the archive or the restore `words` deletes or leaves out with
/// the flags `given`.
pub(crate) fn goes(given: Given, words: &[&str]) -> String {
    let mut goes = Vec::new();
    if words.first() == Some(&"restore") {
        if given.force {
            goes.push("each ignored file whose copy in the archive is damaged");
        }
        if given.from_origin {
            goes.push("each commit and other work that no mirror or origin holds");
        }
        goes.push("the archive once the workspace is back");
    } else {
        if given.force {
            goes.push("each thing that the archive cannot keep and each path that only a repository's mxv.toml declares disposable, which the dry run lists as lost");
        }
        if given.delete_volumes {
            goes.push("the docker volumes of the workspace with the data in them");
        }
        goes.push("the workspace's directory, whose work the archive keeps");
    }
    goes.join(", and ")
}

/// Returns the step for a person that deletes the archive `name`.
fn delete_archive(name: &str) -> Recovery {
    Recovery::after(
        format!(
            "check that you need nothing that the archive holds, because the command deletes {ARCHIVE_GOES}"
        ),
        Given::default().lossy(&removal(name)),
    )
}

/// Returns the steps that finish the restore that rebuilt the workspace
/// `name` and stopped before it deleted the archive, once the workspace's
/// directory `gone` is back.
fn finish_restore(name: &str, gone: Option<&PathBuf>) -> Steps {
    let check = Given::default().checking().call(&restore(name));
    let first = match gone {
        Some(gone) => after(
            format!(
                "put the directory {} back when you still have it; without it, the dry run fails and names the steps that are left",
                seen(gone)
            ),
            check,
        ),
        None => Recovery::Run(check),
    };
    Steps::from(first).or(Recovery::after(
        "check that the workspace holds every commit and file that you need, because the command restores nothing more and deletes the archive that the workspace was restored from, with its pins and its copies of the workspace's files",
        Given::default().lossy(&restore(name)),
    ))
}

/// Returns the repair that puts `lost`, the repositories and mirrors that
/// held pins, back.
pub(crate) fn put_back(lost: &[PathBuf]) -> String {
    let lost: Vec<String> = lost.iter().map(|path| seen(path)).collect();
    format!(
        "put {} back, because the pins of the archive's commits were there",
        lost.join(" and ")
    )
}

/// Returns the steps that abandon the archive `name`, which stopped before it
/// deleted a checkout. The archive can hold the only copy of work that the
/// workspace has lost since, so a person abandons it.
pub(crate) fn abandoned(name: &str) -> Steps {
    let check = Call::typed(vec![
        "repair".to_owned(),
        name.to_owned(),
        "--dry-run".to_owned(),
    ]);
    Steps::from(Recovery::Run(check)).or(Recovery::after(
        "check that the workspace holds every commit and file that you need, because the command deletes the archive's record, its pins, which keep commits and uncommitted work, and its copies of ignored files, and leaves the workspace as it stands",
        Then::Terminal(repair(name)),
    ))
}

/// Returns the repair of the unfinished archive `name`, after `lost`, which
/// held its pins, is back.
pub(crate) fn repaired(name: &str, lost: &[PathBuf]) -> Recovery {
    if lost.is_empty() {
        return Recovery::Run(repair(name));
    }
    after(
        format!(
            "{}; without them, the command moves the archive aside, and no restore brings it back",
            put_back(lost)
        ),
        repair(name),
    )
}

/// Returns the steps of an archive of the workspace `name`, whose name
/// `holder` holds.
fn name_taken(name: &str, holder: &Holder) -> Steps {
    match holder {
        Holder::Older => Steps::from(Recovery::Run(
            Given::default().checking().call(&removal(name)),
        ))
        .or(delete_archive(name)),
        Holder::Rebuilt => finish_restore(name, None),
        Holder::Partly(gone) => finish_restore(name, Some(gone)),
        Holder::Retired(lost) => repaired(name, lost).into(),
        Holder::Retiring => Recovery::Run(repair(name)).into(),
    }
}
