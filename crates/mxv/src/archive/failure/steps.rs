//! The next steps of each [`ArchiveFailure`]. When a failure has several,
//! the first loses nothing, and one that deletes data comes last and says
//! what it deletes.

use std::path::Path;

use crumbkit::help::quote;
use crumbkit::{Call, Recovery, Then};
use multiverse::{MirrorLoss, RepoUrlError, printable};

use super::{ArchiveFailure, Finisher, Given, Holder, Occupant, PinHolder, Repair};
use crate::command::git_in;
use crate::failures::add::path_value;
use crate::failures::clean_words;
use crate::failures::steps::{Steps, resume_step, retry_after};
use crate::question::seen;

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &ArchiveFailure) -> Steps {
    match failure {
        ArchiveFailure::NotFound { .. } | ArchiveFailure::RestoreNotFound { .. } => {
            Recovery::Run(Call::new(&["list"])).into()
        }
        ArchiveFailure::NameTaken { name, holder } => name_taken(name, holder).into(),
        ArchiveFailure::SourceChanged { .. } => retry_after("look at what changed").into(),
        ArchiveFailure::RestoreMirrorMissing {
            name,
            checkouts,
            given,
        } => from_origin(name, checkouts, *given),
        ArchiveFailure::MirrorMissing { mirror, repo, .. } => mirror_missing(mirror, repo.as_deref()),
        ArchiveFailure::Unkeepable { name, given, .. } => {
            Steps::from(retry_after("do what this error says for each item")).or(after(
                "check that you need none of the items that this error lists, because the archive loses them",
                forced(name, *given),
            ))
        }
        ArchiveFailure::InUse { .. } => {
            retry_after("stop that process or move it out of the workspace").into()
        }
        ArchiveFailure::Unusable {
            name,
            folder,
            repairs,
            ..
        } => unusable(name, folder, repairs),
        ArchiveFailure::Unfinished { name, finisher }
        | ArchiveFailure::RestoreUnfinished { name, finisher } => Recovery::Run(match finisher {
            Finisher::Archive => Call::new(&["archive"]).value("workspace", name),
            Finisher::Repair => repair(name),
        })
        .into(),
        ArchiveFailure::PinsGone { name }
        | ArchiveFailure::WorkspaceRemoved { name }
        | ArchiveFailure::RenameUnfinished { name, .. } => Recovery::Run(repair(name)).into(),
        ArchiveFailure::ManifestDisposable { name, given, .. } => manifest_disposable(name, *given),
        ArchiveFailure::RecordTooLarge { .. } => {
            retry_after("move or delete some of the workspace's extra or ignored files").into()
        }
        ArchiveFailure::VolumesInUse {
            name,
            workspace,
            given,
        } => Recovery::after(
            format!(
                "check that you need nothing that the archive holds, because the command deletes it; the docker volumes stay with the workspace {workspace}"
            ),
            removal(
                name,
                Given {
                    delete_volumes: false,
                    ..*given
                },
            ),
        )
        .into(),
        ArchiveFailure::Changed { .. } => {
            retry_after("look at the archive that has the name now, because the command deletes it")
                .into()
        }
        ArchiveFailure::WorkspaceChanged { .. } => {
            retry_after("look at the workspace as it now stands").into()
        }
        ArchiveFailure::RestoreNameTaken {
            name,
            path,
            occupant,
        } => restore_name_taken(name, path, occupant),
        ArchiveFailure::BranchMoved {
            branch,
            pinned,
            repository,
            ..
        } => branch_moved(repository, branch, pinned),
        ArchiveFailure::CommitMissing {
            name,
            commit,
            holder,
            ..
        } => Steps::from(retry_after(match holder {
            PinHolder::Repository(repository) => format!(
                "bring the commit back from a repository that still holds it with {}",
                git_in(repository, &[&"fetch"], &format!("<REPOSITORY> {}", quote(commit)), "fetch")
            ),
            PinHolder::Mirror(mirror) => format!(
                "put the mirror {} back with every reference that it held",
                seen(mirror)
            ),
        }))
        .or(delete_archive(name)),
        ArchiveFailure::RootFileChanged { name, copy, .. } => Steps::from(retry_after(format!(
            "put the archive's file {} back as it was",
            seen(copy)
        )))
        .or(delete_archive(name)),
        ArchiveFailure::IgnoredDamaged { name, given, .. } => after(
            "check that you can do without the files that this error lists, because the workspace comes back without them and mxv then deletes the archive",
            Given {
                force: true,
                ..*given
            }
            .call(&["restore", name]),
        )
        .into(),
        ArchiveFailure::IgnoredTaken { .. } => retry_after(
            "look at what writes these paths into a new checkout, such as a git hook, and stop it",
        )
        .into(),
        ArchiveFailure::HostHookMissing { name, owner } => Recovery::hint(format!(
            "restore {name} with the program whose host profile is {owner}, which checks its files"
        ))
        .into(),
        ArchiveFailure::OriginRefused {
            folder,
            refusal,
            record,
            ..
        } => origin_refused(folder, *refusal, record),
    }
}

/// Returns the step that makes `repair` and then runs `call`.
fn after(repair: impl Into<String>, call: Call) -> Recovery {
    Recovery::after(repair, Then::Run(call))
}

/// Returns `mxv repair` of the records of `name`.
fn repair(name: &str) -> Call {
    Call::new(&["repair"]).value("name", name)
}

/// Returns the archive of the workspace `name` with `--force` and the flags
/// `given`.
fn forced(name: &str, given: Given) -> Call {
    Given {
        force: true,
        ..given
    }
    .call(&["archive", "--workspace", name])
}

/// Returns the removal of the archive `name` with the flags `given`. It asks
/// before it deletes the archive, so a person runs it in a terminal, unless
/// the caller had already answered or asked for a dry run.
fn removal(name: &str, given: Given) -> Then {
    let call = given.call(&["remove", "--archived", name]);
    if given.yes || given.dry_run {
        Then::Run(call)
    } else {
        Then::Terminal(call)
    }
}

/// Returns the step that deletes the archive `name`.
fn delete_archive(name: &str) -> Recovery {
    Recovery::after(
        "check that you need nothing that the archive holds, because the command deletes it with the only copies of its files",
        removal(name, Given::default()),
    )
}

/// Returns the step of an archive of the workspace `name`, whose name
/// `holder` holds.
fn name_taken(name: &str, holder: &Holder) -> Recovery {
    match holder {
        // A restore of the older archive needs the name too, so only the
        // removal of one of the two frees it.
        Holder::Older => delete_archive(name),
        Holder::Rebuilt => Recovery::Run(Call::new(&["restore"]).value("name", name)),
        Holder::Partly(gone) => after(
            format!(
                "put the directory {} back when you still have it; without it, the command changes nothing and names what to remove first",
                seen(gone)
            ),
            Call::new(&["restore"]).value("name", name),
        ),
        Holder::Retired | Holder::Retiring => Recovery::Run(repair(name)),
    }
}

/// Returns the steps of a restore of `name` whose `checkouts` lost their
/// mirrors.
fn from_origin(name: &str, checkouts: &[MirrorLoss], given: Given) -> Steps {
    let call = Given {
        from_origin: true,
        ..given
    }
    .call(&["restore", name]);
    let steps = if checkouts.iter().all(|loss| loss.items.is_empty()) {
        Recovery::Run(call).into()
    } else {
        Steps::from(retry_after(
            "put each mirror that this error lists back with every reference that it held",
        ))
        .or(after(
            "check that you can do without what this error says that only the mirror held, because the workspace comes back without it and mxv then deletes the archive",
            call,
        ))
    };
    steps.or(delete_archive(name))
}

/// Returns the steps of an archive whose clone lost the mirror `mirror`,
/// which `mxv new` of `repo` makes again.
fn mirror_missing(mirror: &str, repo: Option<&Path>) -> Steps {
    let call = Call::new(&["new"]).arg("name");
    let call = match repo {
        Some(repo) => path_value(call, "repo", repo),
        None => call.arg("repo"),
    };
    Steps::from(after(
        "choose a name for another workspace of the same repository, because making one makes the mirror too, and you can remove it once this workspace is archived",
        call,
    ))
    .or(retry_after(format!(
        "put the mirror {} back",
        printable(mirror)
    )))
}

/// Returns the steps of an archive of the workspace `name` that cannot read
/// the checkout `folder`, which each of `repairs` repairs.
fn unusable(name: &str, folder: &str, repairs: &[Repair]) -> Steps {
    let mut steps = repairs.iter().map(|repair| match repair {
        Repair::Hand(text) => retry_after(text),
        Repair::Resume(resume) => resume_step(name, folder, resume),
    });
    let first = steps.next().unwrap_or_else(|| {
        retry_after(format!(
            "repair the checkout {} with git",
            printable(folder)
        ))
    });
    steps.fold(first.into(), Steps::or)
}

/// Returns the steps of an archive with `--yes` of the workspace `name` that
/// only paths which a repository's own `mxv.toml` declares disposable stop.
/// The first works whatever uses the workspace. `mxv clean` skips a workspace
/// in which a unit or another process works, the caller's shell included, so
/// its step says so.
fn manifest_disposable(name: &str, given: Given) -> Steps {
    let asking = Given {
        yes: false,
        ..given
    };
    let answered = Given { yes: true, ..given };
    Steps::from(retry_after(
        "move the paths that this error lists out of the workspace, to a directory that you keep",
    ))
    .or(after(
        "check that the paths that this error lists hold nothing you want to keep, stop the workspace's units and leave its directory, because the command deletes the paths and skips a workspace in use",
        Call::typed(clean_words(name, "--yes")),
    ))
    .or(Recovery::Terminal(
        asking.call(&["archive", "--workspace", name]),
    ))
    .or(after(
        "check that you need neither the paths that this error lists nor anything else that an archive cannot keep, because the archive loses them",
        forced(name, answered),
    ))
}

/// Returns the steps of a restore of `name` while `occupant` holds the name
/// or the directory `path`.
fn restore_name_taken(name: &str, path: &str, occupant: &Occupant) -> Steps {
    let gone = match occupant {
        Occupant::Directory => {
            return retry_after(format!("move {} out of the way", printable(path))).into();
        }
        Occupant::Workspace => None,
        Occupant::Partly(gone) => Some(gone),
    };
    let remove = Recovery::after(
        format!(
            "move what you want to keep out of the workspace {name}, because the command deletes the workspace and keeps the archive"
        ),
        Then::Terminal(Call::new(&["remove"]).value("name", name)),
    );
    let steps = match gone {
        Some(gone) => Steps::from(retry_after(format!(
            "put the directory {} back",
            seen(gone)
        )))
        .or(remove),
        None => remove.into(),
    };
    steps.or(delete_archive(name))
}

/// Returns the steps of a restore whose worktree's branch `branch` of
/// `repository` is no longer at `pinned`. Another name keeps the branch's
/// commits, and the restore then makes the branch at the pinned commit.
fn branch_moved(repository: &Path, branch: &str, pinned: &str) -> Steps {
    let rename = git_in(
        repository,
        &[&"branch", &"-m", &branch],
        "<BRANCH>",
        "branch -m",
    );
    let force = git_in(
        repository,
        &[&"branch", &"--force", &branch, &pinned],
        "",
        "branch --force to the commit in the field pinned",
    );
    Steps::from(retry_after(format!(
        "give the branch another name with {rename}"
    )))
    .or(retry_after(format!(
        "check that you need no commit that only the branch holds, and point it back with {force}"
    )))
}

/// Returns the steps of a restore whose archive's record, the file `record`,
/// holds for the clone `folder` an origin that `refusal` refuses.
fn origin_refused(folder: &str, refusal: RepoUrlError, record: &Path) -> Steps {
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
    Steps::from(retry_after(format!(
        "change the origin of the clone {} in the archive's record {} to {to}",
        printable(folder),
        seen(record)
    )))
    .or(after(
        "choose a name for a new workspace, which has only what origin holds, and leave the archive as it is",
        Call::new(&["new"]).arg("name").arg("repo"),
    ))
}
