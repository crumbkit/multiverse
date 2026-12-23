//! The next step after a technical failure of the multiverse library.

use std::borrow::Cow;
use std::path::Path;

use crumbkit::Recovery;
use multiverse::{Allow, Error, OtherFiles, SshRefusal, printable};

use super::origin::repository_origin_recovery;
use super::{forced, lock_recovery, remove_line};
use crate::command::git_in;
use crate::question::seen;

/// Returns the recovery of a removal that a process outside phase stops.
pub(super) fn remove_in_use_recovery(name: &str, allow: Allow) -> Recovery {
    Recovery::hint(format!(
        "stop that process or move it out of the workspace and run `{}` again, or run `{}`, which removes the workspace under it",
        remove_line(name, allow),
        remove_line(name, forced(allow))
    ))
}

/// Returns the recovery of a removal of `name` that the lock of git's
/// worktree at `path` of `repository` stops.
pub(super) fn locked_recovery(
    name: &str,
    repository: &Path,
    path: &Path,
    allow: Allow,
) -> Recovery {
    Recovery::hint(format!(
        "when nothing else uses the checkout, run {}, and then `{}` again",
        git_in(
            repository,
            &[&"worktree", &"unlock", &path],
            "",
            "worktree unlock"
        ),
        remove_line(name, allow)
    ))
}

/// Returns the recovery of a removal of `name` that commits on no branch
/// of the checkout at `path` stop.
pub(super) fn stray_recovery(name: &str, path: &Path, allow: Allow) -> Recovery {
    Recovery::hint(format!(
        "keep the commits on a branch with {} and run `{}` again; `--delete-unmerged` deletes them",
        git_in(path, &[&"switch", &"-c"], "<BRANCH>", "switch -c"),
        remove_line(name, allow)
    ))
}

/// Returns the recovery of a removal of `name` that commits which origin
/// does not hold stop in the clone at `path`.
pub(super) fn unpushed_recovery(name: &str, path: &Path, allow: Allow) -> Recovery {
    Recovery::hint(format!(
        "push the branches with {} and run `{}` again, which clears the count for a commit that a branch of origin then holds; a tag or note is cleared only by a later `mxv new` or `mxv add` of the repository that refreshes the mirror (a note is not cleared at all, because the mirror holds no notes); `--delete-unmerged` deletes the commits with the clone",
        git_in(path, &[&"push", &"origin", &"HEAD"], "", "push origin HEAD"),
        remove_line(name, allow)
    ))
}

/// Returns the recovery of a removal of `name` that stash entries of the
/// clone at `path` stop.
pub(super) fn stashed_recovery(name: &str, path: &Path, allow: Allow) -> Recovery {
    Recovery::hint(format!(
        "apply or drop the stash entries with {} or {} and run `{}` again; `--force` deletes them with the clone",
        git_in(path, &[&"stash", &"pop"], "", "stash pop"),
        git_in(path, &[&"stash", &"drop"], "", "stash drop"),
        remove_line(name, allow)
    ))
}

/// Returns the next step when `found`, which a stopped restore did not make,
/// is at the directory `path` that it made.
fn other_files(path: &Path, found: &OtherFiles) -> Recovery {
    let path = seen(path);
    Recovery::hint(match found {
        OtherFiles::Link => format!(
            "move or delete the symbolic link {path}, which the stopped restore did not make, and run the command again"
        ),
        OtherFiles::Entries(paths) => format!(
            "move or delete these entries of {path}, which the stopped restore did not make, and run the command again: {}",
            crate::question::listed(paths)
        ),
    })
}

/// Returns the next step when git could not fetch from `origin`.
fn mirror_fetch_failed(origin: &str) -> Recovery {
    let (word, stands) = command_origin(origin);
    Recovery::hint(format!(
        "check that the machine is online and that `git ls-remote {word}` works with your credentials{stands}, and run the command again"
    ))
}

/// Returns the next step when `origin` has no default branch.
fn origin_no_branch(origin: &str) -> Recovery {
    let (word, stands) = command_origin(origin);
    Recovery::hint(format!(
        "push a commit to the default branch of {origin}, or check that `git ls-remote --symref {word} HEAD` names a branch{stands}, and run the command again"
    ))
}

/// Returns `origin` as a word of a command that a person can paste, and
/// nothing more, or the placeholder `<ORIGIN>` and the words that say what
/// it stands for.
fn command_origin(origin: &str) -> (Cow<'_, str>, &'static str) {
    command_word(origin).map_or(
        (
            Cow::Borrowed("<ORIGIN>"),
            ", replacing <ORIGIN> with the origin that the error names",
        ),
        |word| (word, ""),
    )
}

/// Returns the next step after a technical failure of the library.
pub(super) fn library_recovery(error: &Error) -> Recovery {
    match error {
        Error::RepositoryNotFound { .. } => {
            Recovery::hint("pass --repo the path of a git repository that has a working tree")
        }
        Error::NoOrigin { repository } => {
            Recovery::hint(format!("add a remote named origin to {}", seen(repository)))
        }
        Error::OriginRefused {
            repository,
            refusal,
        } => repository_origin_recovery(repository, *refusal),
        Error::EmptyOrigin { repository } => Recovery::hint(format!(
            "push an initial commit to the default branch of origin, such as with `git commit --allow-empty -m 'Start' && git push -u origin HEAD:main` in {}, and run the command again",
            seen(repository)
        )),
        Error::NoDefaultBranch { repository } => Recovery::hint(format!(
            "push an initial commit to the default branch of origin, or run `git remote set-head origin --auto` in {} when origin already has one",
            seen(repository)
        )),
        Error::OriginNoBranch { origin, .. } => origin_no_branch(&printable(&origin.to_string())),
        Error::ProgramMissing { .. } => Recovery::hint("install git and put it on PATH"),
        Error::CommandFailed { .. } => {
            Recovery::hint("fix the cause that git's message names, and run the command again")
        }
        Error::TimedOut { operation, dir, .. } => Recovery::hint(format!(
            "check that git {operation} can finish in {}, such as that its origin answers and no other git command holds a lock there, and run the command again; when `mxv list` still lists the workspace, `mxv remove <NAME> --force` removes what is left",
            seen(dir)
        )),
        Error::StateUnreadable { path, .. } => {
            Recovery::hint(format!("make {} readable", seen(path)))
        }
        Error::CorruptRecord { path, .. } => Recovery::hint(format!(
            "repair {} or delete it, which makes mxv forget that workspace",
            seen(path)
        )),
        Error::NewerRecord { .. } => {
            Recovery::hint("upgrade mxv to the version that wrote the record, or a later one")
        }
        Error::Inaccessible { path, .. } => Recovery::hint(format!(
            "make the directories above {} searchable, and run the command again",
            seen(path)
        )),
        Error::MismatchedRecord { path, .. } => Recovery::hint(format!(
            "rename {} to the name that it holds, or delete it, which makes mxv forget that workspace",
            seen(path)
        )),
        Error::Unwritable { path, .. } => Recovery::hint(format!(
            "make {} writable, and run the command again",
            seen(path)
        )),
        Error::ProcessUnstartable { process, .. } => Recovery::hint(format!(
            "check that the cwd of {process} in mxv.toml exists in the checkout, and run the command again"
        )),
        Error::ProcessTable { .. } => Recovery::hint("put ps on PATH, and run the command again"),
        Error::UnsupportedOs { .. } => Recovery::hint(
            "run mxv on a version of the operating system whose process table it reads, and report the version and the message",
        ),
        Error::NoFreePort { .. } => Recovery::hint(
            "widen `ports_range` in the config file, or remove workspaces that hold ports you no longer need",
        ),
        Error::MirrorBusy { .. } => Recovery::hint(
            "wait for the other mxv command that fetches the mirror to finish, such as another `mxv new` of the same repository, and run the command again",
        ),
        Error::MirrorFetchFailed {
            record_removed: true,
            ..
        } => Recovery::hint("run the command again to fetch the mirror from its origin"),
        Error::MirrorFetchFailed { origin, .. } => mirror_fetch_failed(&origin.to_string()),
        Error::SshRefused {
            login,
            port,
            refusal,
            ..
        } => ssh_recovery(
            &printable(error.ssh_host().unwrap_or(login)),
            &printable(login),
            *port,
            *refusal,
        ),
        Error::TemplateInvalid { path, .. } => Recovery::hint(format!(
            "fix {} as the README's section on templates describes, with a top-level [template] table that lists its origins, or move it out of the templates directory, and run the command again; `--manifest <FILE>` copies a file of your choice in place of a template",
            seen(path)
        )),
        Error::TemplateAmbiguous { origin, .. } => Recovery::hint(format!(
            "list {} in the [template] table of one template only, or pass `--manifest <FILE>` to choose the file, and run the command again",
            printable(origin)
        )),
        Error::ManifestUntrusted { path, .. } => Recovery::hint(format!(
            "read {}, copy it to a file of your own outside every git repository and outside the workspaces' root, such as a template in the config directory's `mxv/templates`, and pass that file to `--manifest`",
            seen(path)
        )),
        Error::Busy { .. } | Error::GrantsBusy { .. } | Error::KeychainRefused { .. } => {
            lock_recovery(error)
        }
        Error::DatedNamesTaken { name, last } => Recovery::hint(format!(
            "rename or remove a workspace or archive that holds a dated name of {name}, such as {last}, then run `mxv repair {name}` again"
        )),
        Error::StoppedRestoreHoldsOtherFiles { path, found, .. } => other_files(path, found),
        Error::DockerMissing { .. } => Recovery::hint(
            "install docker and put it on PATH, and run the command again; a workspace that has run containers needs docker until `mxv remove` removes it",
        ),
        Error::DockerNoAddressPool { .. } => Recovery::hint(
            "list docker's networks with `docker network ls`, remove the ones nothing uses with `docker network prune`, or add address pools under `default-address-pools` in the docker daemon's settings, and run the command again",
        ),
        Error::DockerComposeMissing { .. } => Recovery::hint(
            "install the docker compose plugin, such as with Docker Desktop or your package manager's docker-compose-plugin, and run the command again",
        ),
        Error::DockerUnavailable { .. } => Recovery::hint(
            "start the docker daemon, such as by opening Docker Desktop, and run the command again",
        ),
        Error::DockerFailed { operation, .. } => Recovery::hint(format!(
            "read docker's message, fix what `docker {operation}` reports, such as an image name that cannot be pulled, and run the command again"
        )),
        Error::DockerForeign { kind, name } => Recovery::hint(format!(
            "find out who made the docker {kind} {}, rename or remove it with docker if nobody needs it, and run the command again",
            printable(name)
        )),
        Error::Phase { .. } => Recovery::hint(
            "read phase's message, fix what it names, and run the command again; `mxv status` shows what runs",
        ),
        Error::StateChanged { .. } => Recovery::hint(
            "another mxv command changed the workspace meanwhile; run the command again",
        ),
        Error::TransitionRefused { .. }
        | Error::MismatchedCheckout { .. }
        | Error::WrongLock { .. }
        | Error::HostMismatch { .. } => Recovery::hint(
            "this is a defect of mxv, and no command should reach it; report it with the command that you ran",
        ),
        Error::OtherHost { owner, .. } => Recovery::hint(format!(
            "the program whose host profile is {owner} made it; change or remove it with that program"
        )),
        Error::ArchiveUnfinished { name, readable } => Recovery::hint(if *readable {
            format!(
                "run `mxv archive {name}`, which finishes the archive that an older mxv started, or `mxv remove {name}` when that archive refuses"
            )
        } else {
            format!(
                "read why the archive record of {name} cannot be read in `mxv list --archived`, then move it aside by hand or run `mxv remove {name}`"
            )
        }),
        Error::RecordMissing { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. } => Recovery::Retry,
        _ => Recovery::Retry,
    }
}

/// Returns `word` when a shell reads it as it is written, and `None`
/// otherwise. An origin and its user name can be text that somebody else
/// wrote, so a command that a person can paste holds one only when it is
/// plain, and a placeholder such as `<HOST>` otherwise. A word with a `~`,
/// as in `git@git.sr.ht:~someone/app`, comes in single quotes, because some
/// shells expand a `~` or read it as a pattern.
fn command_word(word: &str) -> Option<Cow<'_, str>> {
    let plain =
        |character: char| character.is_ascii_alphanumeric() || "@._+-:/%~".contains(character);
    (!word.starts_with('-') && word.chars().all(plain)).then(|| {
        if word.contains('~') {
            Cow::Owned(format!("'{word}'"))
        } else {
            Cow::Borrowed(word)
        }
    })
}

/// Returns what a person does about ssh's `refusal` to connect to `host`
/// as `login`, which is `user@host` or `host`, on `port`. A changed host key
/// may mean that someone stands between the person and the host, so its
/// advice never says to accept the new key without finding out why it
/// changed. An IPv6 address loses its brackets, which ssh takes only in a
/// URL.
fn ssh_recovery(host: &str, login: &str, port: Option<u16>, refusal: SshRefusal) -> Recovery {
    let bare = |text: &str| text.replace(['[', ']'], "");
    let (login, name) = (bare(login), bare(host));
    // The host alone is enough to check a host key, so a login that is not
    // plain gives way to its host before it gives way to a placeholder.
    let name = command_word(&name).unwrap_or(Cow::Borrowed("<HOST>"));
    let login = command_word(&login).unwrap_or_else(|| name.clone());
    let ssh = port.map_or_else(
        || format!("ssh {login}"),
        |port| format!("ssh -p {port} {login}"),
    );
    // A known hosts file names a host on another port as `[host]:port`,
    // which a shell would read as a pattern unless it is quoted.
    let known = port.map_or_else(|| name.to_string(), |port| format!("'[{name}]:{port}'"));
    let stands = if name == "<HOST>" {
        ", replacing <HOST> with the host that the error names"
    } else {
        ""
    };
    Recovery::hint(match refusal {
        SshRefusal::AuthenticationFailed => format!(
            "load your key into ssh-agent with `ssh-add`, check that `ssh-add -l` lists a key that {host} accepts, and run the command again"
        ),
        SshRefusal::HostKeyUnverified => format!(
            "run `{ssh}` in a terminal once{stands}, compare the fingerprint it shows with the one that {host} publishes, answer yes if they match, and run the command again"
        ),
        SshRefusal::HostKeyChanged => format!(
            "the key of {host} differs from the one in your known hosts file; find out why before you trust it, then remove the old key with `ssh-keygen -R {known}`, connect once by hand with `{ssh}`{stands}, and run the command again"
        ),
    })
}
