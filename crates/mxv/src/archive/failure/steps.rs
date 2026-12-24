//! The next steps of each [`ArchiveFailure`].
//!
//! The first step loses nothing. A step that can lose work, such as one
//! with `--force`, the removal of an archive, or a restore that deletes an
//! archive which the caller has not seen, comes after it and names what
//! goes. A person takes it in a terminal, without `--yes` also when the
//! caller gave the flag, because that yes answered another question.

use std::path::{Path, PathBuf};

use crumbkit::help::quote;
use crumbkit::{Call, Recovery, Then};
use multiverse::{RepoUrlError, in_quotes};

use super::{ArchiveFailure, Finisher, Given, Holder, Occupant, PinHolder, Repair};
use crate::command::git_in;
use crate::failures::add::path_value;
use crate::failures::clean_words;
use crate::failures::removal::REMOVED_TOO;
use crate::failures::steps::{Steps, resume_step, retry_after};
use crate::question::seen;

/// What the removal of an archive deletes.
pub(crate) const ARCHIVE_GOES: &str = "the archive with the commits, the uncommitted work and the files that only it holds, and, when its workspace is gone, the service data of that workspace and the secrets that mxv saved for it in the login Keychain";

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &ArchiveFailure) -> Steps {
    match failure {
        ArchiveFailure::NotFound { .. } | ArchiveFailure::RestoreNotFound { .. } => {
            Recovery::Run(Call::new(&["list"])).into()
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
        ArchiveFailure::ManifestDisposable { name, given, .. } => manifest_disposable(name, *given),
        ArchiveFailure::RecordTooLarge { name, given, .. } => again(
            "move some of the workspace's extra or ignored files out of it",
            *given,
            &archive(name),
        ),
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

/// Returns the next steps of `failure`, a refusal of `mxv restore`.
fn restore_steps(failure: &ArchiveFailure) -> Steps {
    match failure {
        ArchiveFailure::RestoreMirrorMissing { name, given, .. } => again(
            "put each mirror that this error lists back as it was, with every reference that it held",
            *given,
            &restore(name),
        )
        .or(Recovery::after(
            format!(
                "when a mirror is gone for good, check that you can do without what this error says that only the mirror held and without each commit that origin no longer holds{}, because the workspace comes back without them and mxv then deletes the archive",
                if given.force {
                    ", and without each ignored file whose copy in the archive is damaged"
                } else {
                    ""
                }
            ),
            Given {
                from_origin: true,
                ..*given
            }
            .lossy(&restore(name)),
        ))
        .or(delete_archive(name)),
        ArchiveFailure::RestoreNameTaken {
            name,
            path,
            occupant,
            given,
        } => match occupant {
            Occupant::Directory => again(
                format!("move {} out of the way", in_quotes(path)),
                *given,
                &restore(name),
            ),
            Occupant::Workspace => {
                let check = Call::typed(vec![
                    "remove".to_owned(),
                    name.clone(),
                    "--dry-run".to_owned(),
                ]);
                Steps::from(Recovery::Run(check))
                    .or(remove_workspace(name))
                    .or(delete_archive(name))
            }
            Occupant::Partly(gone) => finish_restore(name, Some(gone))
                .or(remove_workspace(name))
                .or(delete_archive(name)),
        },
        // Another name keeps the branch's commits, and the restore then makes
        // the branch at the archived commit.
        ArchiveFailure::BranchMoved {
            name,
            branch,
            repository,
            given,
            ..
        } => {
            let rename = git_in(
                repository,
                &[&"branch", &"-m", &branch.as_str()],
                "<BRANCH>",
                "branch -m",
            );
            again(
                format!("give the branch another name with {rename}, which keeps its commits"),
                *given,
                &restore(name),
            )
        }
        ArchiveFailure::CommitMissing {
            name,
            commit,
            holder,
            given,
            ..
        } => {
            let repair = commit_back(holder, commit);
            again(repair, *given, &restore(name)).or(delete_archive(name))
        }
        ArchiveFailure::RootFileChanged {
            name, copy, given, ..
        } => again(archived_file(copy), *given, &restore(name)).or(delete_archive(name)),
        ArchiveFailure::IgnoredDamaged {
            name, tar, given, ..
        } => again(archived_file(tar), *given, &restore(name)).or(Recovery::after(
            format!(
                "when it is gone for good, check that you can do without the files that this error lists{}, because the workspace comes back without them and mxv then deletes the archive",
                if given.from_origin {
                    " and without each commit that no mirror or origin holds"
                } else {
                    ""
                }
            ),
            Given {
                force: true,
                ..*given
            }
            .lossy(&restore(name)),
        )),
        ArchiveFailure::IgnoredTaken { name, given, .. } => again(
            "look at what writes these paths into a new checkout, such as a git hook, and stop it",
            *given,
            &restore(name),
        ),
        ArchiveFailure::OriginRefused {
            name,
            folder,
            refusal,
            record,
            given,
        } => origin_refused(name, folder, *refusal, record, *given),
        ArchiveFailure::RepositoryGone { name, path, given } => {
            again(repository_back(path), *given, &restore(name))
        }
        ArchiveFailure::HostHookMissing { name, owner } => Recovery::hint(format!(
            "restore {name} with the program whose host profile is {owner}, which checks its files"
        ))
        .into(),
        ArchiveFailure::NotFound { .. }
        | ArchiveFailure::NameTaken { .. }
        | ArchiveFailure::SourceChanged { .. }
        | ArchiveFailure::MirrorMissing { .. }
        | ArchiveFailure::Unkeepable { .. }
        | ArchiveFailure::InUse { .. }
        | ArchiveFailure::Unusable { .. }
        | ArchiveFailure::Unfinished { .. }
        | ArchiveFailure::PinsGone { .. }
        | ArchiveFailure::WorkspaceRemoved { .. }
        | ArchiveFailure::RenameUnfinished { .. }
        | ArchiveFailure::ManifestDisposable { .. }
        | ArchiveFailure::RecordTooLarge { .. }
        | ArchiveFailure::VolumesInUse { .. }
        | ArchiveFailure::Changed { .. }
        | ArchiveFailure::WorkspaceChanged { .. }
        | ArchiveFailure::RestoreNotFound { .. }
        | ArchiveFailure::RestoreUnfinished { .. } => steps(failure),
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

/// Returns the steps of a restore of `name` with the flags `given` whose
/// archive changed after the question. The caller has not seen the archive
/// that is there now, so a person runs the restore that deletes it.
pub(crate) fn restore_changed(name: &str, given: Given) -> Steps {
    let look = "look at the archive that has the name now";
    after_a_look(look, &goes(given, &restore(name)), given, &restore(name))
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

/// Returns the step for a person that removes the workspace `name`.
fn remove_workspace(name: &str) -> Recovery {
    Recovery::after(
        format!(
            "move what you want to keep out of the workspace {name}, because the command deletes the workspace with its checkouts, {REMOVED_TOO}, and keeps the archive"
        ),
        Then::Terminal(Call::new(&["remove"]).value("name", name)),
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

/// Returns the step that makes the mirror of `repo` again.
fn new_mirror(repo: Option<&Path>) -> Recovery {
    let call = Call::new(&["new"]).arg("name");
    let call = match repo {
        Some(repo) => path_value(call, "repo", repo),
        None => call.arg("repo"),
    };
    after(
        "when it is gone for good, make another workspace of the same repository, whose name you choose, which makes a mirror with what origin holds",
        call.flag("no_sweep"),
    )
}

/// Returns the steps of an archive of the workspace `name` that holds work
/// which an archive cannot keep, beside `manifest`, the paths that only a
/// repository's `mxv.toml` declares disposable.
fn unkeepable(name: &str, manifest: &[String], given: Given) -> Steps {
    let volumes = if given.delete_volumes {
        ", and deletes the docker volumes of the workspace with the data in them"
    } else {
        ""
    };
    let declared = if manifest.is_empty() {
        ""
    } else {
        ", and deletes each path that this error says only the repository's mxv.toml declares disposable"
    };
    again(
        "finish, commit, push or move out each item that this error lists, and abort, discard or delete nothing without asking a person",
        given,
        &archive(name),
    )
    .or(Recovery::after(
        format!(
            "check that you need none of what goes, because the command loses each item that this error lists{declared}{volumes}"
        ),
        Given {
            force: true,
            ..given
        }
        .lossy(&archive(name)),
    ))
}

/// Returns the steps of an archive of the workspace `name` that cannot read
/// the checkout `folder`, which each of `repairs` repairs.
fn unusable(name: &str, folder: &str, repairs: &[Repair], given: Given) -> Steps {
    match repairs.first() {
        Some(Repair::Hand(text)) => again(text, given, &archive(name)),
        Some(Repair::Resume(resume)) => resume_step(name, folder, resume).into(),
        None => again(
            format!("repair the checkout {} with git", in_quotes(folder)),
            given,
            &archive(name),
        ),
    }
}

/// Returns the steps of an archive with `--yes` of the workspace `name` that
/// only paths that a repository's own `mxv.toml` declares disposable stop. The
/// error lists them, and no step repeats what a repository chose. The first works whatever uses the workspace. `mxv clean` skips a
/// workspace in which a unit or another process works, the caller's shell
/// included, so its step says so.
fn manifest_disposable(name: &str, given: Given) -> Steps {
    let volumes = if given.delete_volumes {
        ", and the docker volumes with the data in them"
    } else {
        ""
    };
    let moved =
        "move the paths that this error lists out of the workspace, to a directory that you keep";
    // With `--delete-volumes` the archive itself is a step below, for a
    // person, so its dry run comes first and no retry.
    Steps::from(if given.loses() {
        after(moved, given.checking().call(&archive(name)))
    } else {
        retry_after(moved)
    })
    .or(Recovery::after(
        "check that you need nothing in the paths that this error lists, stop the workspace's units and leave its directory, because the command deletes these paths and every other disposable directory of the workspace, such as target/ and node_modules/, and skips a workspace in use; the archive still follows it",
        Then::Terminal(Call::typed(clean_words(name))),
    ))
    .or(Recovery::after(
        format!("check that you need nothing in the paths that this error lists, because the archive deletes them{volumes}"),
        given.lossy(&archive(name)),
    ))
    .or(Recovery::after(
        format!(
            "check that you need nothing in the paths that this error lists and nothing else that an archive cannot keep, because the archive deletes both{volumes}"
        ),
        Given {
            force: true,
            ..given
        }
        .lossy(&archive(name)),
    ))
}

/// Returns the repair that brings `commit`, which `holder` held, back.
fn commit_back(holder: &PinHolder, commit: &str) -> String {
    match holder {
        PinHolder::Repository(repository) => format!(
            "bring the commit back from a repository that still holds it with {}",
            git_in(
                repository,
                &[&"fetch"],
                &format!("<REPOSITORY> {}", quote(commit)),
                "fetch"
            )
        ),
        PinHolder::Mirror(mirror) => format!(
            "put the mirror {} back as it was, with every reference that it held",
            seen(mirror)
        ),
    }
}

/// Returns the repair that puts the repository `path` back.
fn repository_back(path: &Path) -> String {
    let path = seen(path);
    format!("put the repository {path} back, because the archived checkout is a worktree of it")
}

/// Returns the repair that puts the file `file` of an archive back.
fn archived_file(file: &Path) -> String {
    format!("put the archive's file {} back as it was", seen(file))
}

/// Returns the steps of a restore of `name` whose archive's record, the file
/// `record`, holds for the clone `folder` an origin that `refusal` refuses.
fn origin_refused(
    name: &str,
    folder: &str,
    refusal: RepoUrlError,
    record: &Path,
    given: Given,
) -> Steps {
    let to = match refusal {
        RepoUrlError::UserInfo => "a URL without the user name and password",
        RepoUrlError::Query => "a URL without the query and fragment",
        RepoUrlError::Scheme => "an ssh, git, http or https URL or a path on this machine",
        RepoUrlError::Option => "a URL that does not start with `-`",
        RepoUrlError::Host => {
            "a URL with its host in ASCII form, such as xn--bcher-kva.example, or with a host name in place of an IPv6 address with a zone"
        }
        RepoUrlError::Port => "a URL whose port is a number from 0 to 65535",
        RepoUrlError::Malformed | _ => "a URL that names a host and a path",
    };
    again(
        format!(
            "change the origin of the clone {} in the archive's record {} to {to}",
            in_quotes(folder),
            seen(record)
        ),
        given,
        &restore(name),
    )
    .or(after(
        "choose a name for a new workspace, which has only what origin holds, and leave the archive as it is",
        Call::new(&["new"]).arg("name").arg("repo").flag("no_sweep"),
    ))
}
