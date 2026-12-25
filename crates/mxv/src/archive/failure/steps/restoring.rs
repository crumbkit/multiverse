//! The next steps of a restore that was refused.

use std::path::Path;

use crumbkit::help::quote;
use crumbkit::{Call, Recovery, Then};
use multiverse::{RepoUrlError, in_quotes};

use super::super::{ArchiveFailure, Given, Occupant, PinHolder};
use super::{after, after_a_look, again, delete_archive, finish_restore, goes, restore, steps};
use crate::command::git_in;
use crate::failures::removal::REMOVED_TOO;
use crate::failures::steps::Steps;
use crate::question::seen;

/// Returns the next steps of `failure`, a refusal of `mxv restore`.
pub(super) fn restore_steps(failure: &ArchiveFailure) -> Steps {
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

/// Returns the steps of a restore of `name` with the flags `given` whose
/// archive changed after the question. The caller has not seen the archive
/// that is there now, so a person runs the restore that deletes it.
pub(crate) fn restore_changed(name: &str, given: Given) -> Steps {
    let look = "look at the archive that has the name now";
    after_a_look(look, &goes(given, &restore(name)), given, &restore(name))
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
