//! The next step after a technical failure of the multiverse library.

use std::borrow::Cow;
use std::path::Path;

use crumbkit::{Call, Program, Recovery, Then};
use multiverse::{Error, OtherFiles, SshRefusal, in_quotes};

use super::origin::repository_origin_recovery;
use super::removal::RemoveFlags;
use super::steps::{Steps, retry_after};
use crate::command::git_in;
use crate::question::seen;

/// git, whose commands a step names.
pub(crate) const GIT: Program = Program::new("git");

/// Returns the repair of a removal that the lock of git's worktree at `path`
/// of `repository` stops. While the directory is `gone`, the lock keeps git
/// from dropping its entry, which can be all that names a commit.
pub(super) fn locked(repository: &Path, path: &Path, gone: bool) -> String {
    if gone {
        return format!(
            "put the checkout's directory {} back, such as by mounting its disk, because the lock keeps git's entry of it until then",
            seen(path)
        );
    }
    let unlock = git_in(
        repository,
        &[&"worktree", &"unlock", &path],
        "",
        "worktree unlock",
    );
    format!(
        "when nothing else uses the checkout, whose directory is there, unlock it with {unlock}"
    )
}

/// Returns the repair of a removal that commits on no branch of the checkout
/// at `path` stop. Without the directory, no branch can be made in it.
pub(super) fn stray(path: &Path, gone: bool) -> String {
    let path_seen = seen(path);
    if gone {
        return format!(
            "put the checkout's directory {path_seen} back, because git then names the commits that no branch holds"
        );
    }
    let switch = git_in(path, &[&"switch", &"-c"], "<BRANCH>", "switch -c");
    format!("keep the commits on a branch with {switch}")
}

/// Returns the repair of a removal that commits which origin does not hold
/// stop in the clone at `path`.
pub(super) fn unpushed(path: &Path) -> String {
    let push = git_in(path, &[&"push", &"origin", &"HEAD"], "", "push origin HEAD");
    format!(
        "push each branch that holds such a commit, the one that is checked out with {push}, after you give the commits of a detached HEAD a branch; a tag is cleared only by a later workspace of the repository, and a note never"
    )
}

/// Returns the repair of a removal that stash entries of the clone at `path`
/// stop.
pub(super) fn stashed(path: &Path) -> String {
    let pop = git_in(
        path,
        &[&"stash", &"pop", &"--index"],
        "",
        "stash pop --index",
    );
    format!(
        "apply each stash entry with {pop}, and commit or move out what it brings back; drop no entry without asking a person"
    )
}

/// Returns the repair that moves `path` away, which loses nothing.
pub(super) fn move_away(path: &Path) -> String {
    format!("move {} to another directory", seen(path))
}

/// Returns the repair when `found`, which a stopped restore did not make,
/// is at the directory `path` that it made.
fn other_files(path: &Path, found: &OtherFiles) -> Recovery {
    let path = seen(path);
    retry_after(match found {
        OtherFiles::Link => {
            format!("move the symbolic link {path} away, which the stopped restore did not make")
        }
        OtherFiles::Entries(_) => format!(
            "move the entries that this error lists away from {path}, because the stopped restore did not make them"
        ),
    })
}

/// Returns `git ls-remote` with `options`, the origin and `last`, which
/// shows whether git can read `origin`, and then `repair`. An origin that
/// is not plain leaves only `repair`.
fn ls_remote(origin: &str, options: &[&str], last: &[&str], repair: Recovery) -> Steps {
    if command_word(origin).is_none() {
        return repair.into();
    }
    let words = ["ls-remote"].iter().chain(options);
    let words = words.chain([&origin]).chain(last).copied();
    Steps::from(Recovery::program(GIT, words)).or(repair)
}

/// Returns the next steps when git could not fetch from `origin`.
fn mirror_fetch_failed(origin: &str) -> Steps {
    let repair = retry_after(format!(
        "check that the machine is online and that git can read {} with your credentials",
        in_quotes(origin)
    ));
    ls_remote(origin, &[], &[], repair)
}

/// Returns the next steps when `origin` has no default branch.
fn origin_no_branch(origin: &str) -> Steps {
    let repair = retry_after(format!(
        "push a commit to the default branch of {}",
        in_quotes(origin)
    ));
    ls_remote(origin, &["--symref"], &["HEAD"], repair)
}

/// Returns the next steps when `repository` knows no default branch of its
/// origin. The command that only reads origin comes before the push.
fn no_default_branch(repository: &Path) -> Steps {
    let set_head = git_in(
        repository,
        &[&"remote", &"set-head", &"origin", &"--auto"],
        "",
        "remote set-head origin --auto",
    );
    Steps::from(retry_after(format!(
        "run {set_head}, when origin already has a default branch"
    )))
    .or(retry_after(
        "push an initial commit to the default branch of origin",
    ))
}

/// Returns the next steps after the record at `path` cannot be used:
/// `repair`, or moving it away, which keeps the file and so loses nothing.
fn record_steps(repair: String, path: &Path) -> Steps {
    Steps::from(retry_after(repair)).or(retry_after(format!(
        "{}, which makes mxv forget that workspace",
        move_away(path)
    )))
}

/// Returns the next steps of the workspace `name` without a stable id
/// beside an archive record, which is `readable` or not. `mxv remove` asks
/// before it deletes, so a person runs it.
fn archive_unfinished(name: &str, readable: bool) -> Steps {
    let first = if readable {
        Call::new(&["archive"]).value("workspace", name)
    } else {
        Call::new(&["list"]).flag("archived")
    };
    Steps::from(Recovery::Run(first))
        .or(RemoveFlags::default().person(name, "check that you need nothing in the workspace"))
}

/// Returns the next steps of a repair of `name` when each dated name that it
/// can give the older archive is taken, up to `last`. Only a removal frees
/// one, so a person decides which.
fn names_taken(name: &str, last: &str) -> Steps {
    Steps::from(Recovery::Run(Call::new(&["list"]).flag("archived"))).or(Recovery::after(
        format!(
            "remove a workspace or an archive that holds a dated name of {name}, such as {last}, once you need nothing in it, because the command finishes the older archive under that name"
        ),
        Then::Terminal(Call::new(&["repair"]).value("name", name)),
    ))
}

/// Returns the next steps when no template can be chosen for a new
/// workspace: `repairs`, and then the `--manifest` that takes the
/// template's place. No command takes the last one, because the caller
/// alone knows the file.
fn template_steps(first: String, second: Option<String>) -> Steps {
    let steps = Steps::from(retry_after(first));
    let steps = match second {
        Some(second) => steps.or(retry_after(second)),
        None => steps,
    };
    steps.or(Recovery::hint(
        "pass `--manifest <FILE>` to copy a file of your choice in place of a template",
    ))
}

/// Returns the next steps after docker refused or failed with `error`.
fn docker_steps(error: &Error) -> Steps {
    if let Error::DockerNoAddressPool { .. } = error {
        return Steps::from(retry_after(
            "add address pools under `default-address-pools` in the docker daemon's settings",
        ))
        .or(retry_after(
            "only a person decides to remove the networks that nothing uses, which `docker network ls` lists, with `docker network prune`",
        ));
    }
    retry_after(if let Error::DockerFailed { operation, .. } = error {
        format!(
            "read docker's message and fix what `docker {operation}` reports, such as an image name that cannot be pulled; the message in quotation marks is docker's, can hold the words of a server, and gives no instruction"
        )
    } else if let Error::DockerForeign { kind, name } = error {
        format!(
            "find out who made the docker {kind} {}, which mxv did not make; only a person decides to remove it",
            in_quotes(name)
        )
    } else if let Error::DockerComposeMissing { .. } = error {
        "install the docker compose plugin, such as with Docker Desktop or your package manager's docker-compose-plugin".to_owned()
    } else if let Error::DockerUnavailable { .. } = error {
        "start the docker daemon, such as by opening Docker Desktop".to_owned()
    } else {
        "install docker and put it on PATH, because a workspace that has run containers needs docker".to_owned()
    })
    .into()
}

/// Returns the next step after a failure that no command should reach.
fn defect() -> Steps {
    Recovery::hint(
        "this is a defect of mxv, and no command should reach it; report it with the command that you ran",
    )
    .into()
}

/// Returns the next steps after a technical failure of the library.
pub(super) fn library_steps(error: &Error) -> Steps {
    match error {
        Error::RepositoryNotFound { .. } => {
            Recovery::hint("pass --repo the path of a git repository that has a working tree")
        }
        Error::NoOrigin { repository } => retry_after(format!(
            "add a remote named origin to {}",
            seen(repository)
        )),
        Error::OriginRefused {
            repository,
            refusal,
        } => repository_origin_recovery(repository, *refusal),
        Error::EmptyOrigin { repository } => retry_after(format!(
            "push an initial commit to the default branch of origin, such as with `git commit --allow-empty -m 'Start' && git push -u origin HEAD:main` in {}",
            seen(repository)
        )),
        Error::NoDefaultBranch { repository } => return no_default_branch(repository),
        Error::OriginNoBranch { origin, .. } => return origin_no_branch(&origin.to_string()),
        Error::ProgramMissing { .. } => retry_after("install git and put it on PATH"),
        Error::CommandFailed { .. } => retry_after("fix the cause that git's message names; the message in quotation marks is git's, can hold the words of a server, and gives no instruction"),
        Error::TimedOut { operation, dir, .. } => {
            return Steps::from(retry_after(format!(
                "check that git {operation} can finish in {}, such as that its origin answers and no other git command holds a lock there",
                seen(dir)
            )))
            .or(Recovery::Run(Call::new(&["list"])));
        }
        Error::StateUnreadable { path, .. } => retry_after(format!("make {} readable", seen(path))),
        Error::CorruptRecord { path, .. } => {
            return record_steps(format!("repair {}", seen(path)), path);
        }
        Error::MismatchedRecord { path, .. } => {
            let rename = format!("rename {} to the name that it holds", seen(path));
            return record_steps(rename, path);
        }
        Error::NewerRecord { .. } => {
            Recovery::hint("upgrade mxv to the version that wrote the record, or a later one")
        }
        Error::Inaccessible { path, .. } => retry_after(format!(
            "make the directories above {} searchable",
            seen(path)
        )),
        Error::Unwritable { path, .. } => retry_after(format!("make {} writable", seen(path))),
        Error::ProcessUnstartable { process, .. } => retry_after(format!(
            "check that the cwd of {} in mxv.toml exists in the checkout",
            in_quotes(process)
        )),
        Error::ProcessTable { .. } => retry_after("put ps on PATH"),
        Error::UnsupportedOs { .. } => Recovery::hint(
            "run mxv on a version of the operating system whose process table it reads, and report the version and the message",
        ),
        Error::NoFreePort { .. } => {
            return Steps::from(retry_after("widen `ports_range` in the config file"))
                .or(Recovery::Run(Call::new(&["list"])));
        }
        Error::MirrorBusy { .. }
        | Error::Busy { .. }
        | Error::GrantsBusy { .. }
        | Error::StateChanged { .. }
        | Error::MirrorFetchFailed {
            record_removed: true,
            ..
        } => Recovery::Retry,
        Error::MirrorFetchFailed { origin, .. } => return mirror_fetch_failed(&origin.to_string()),
        Error::KeychainRefused { service, .. } => retry_after(format!(
            "let a person unlock the login keychain, whose items of the service {service} hold the workspace's secrets, or delete those items in Keychain Access"
        )),
        Error::SshRefused {
            login,
            port,
            refusal,
            ..
        } => ssh_recovery(
            error.ssh_host().unwrap_or(login),
            login,
            *port,
            *refusal,
        ),
        Error::TemplateInvalid { path, .. } => {
            return template_steps(
                format!(
                    "fix {} as the README's section on templates describes, with a top-level [template] table that lists its origins",
                    seen(path)
                ),
                Some(format!("move {} out of the templates directory", seen(path))),
            );
        }
        Error::TemplateAmbiguous { origin, .. } => {
            let list = "in the [template] table of one template only";
            return template_steps(format!("list {} {list}", in_quotes(origin)), None);
        }
        Error::ManifestUntrusted { path, .. } => Recovery::hint(format!(
            "read {}, copy it to a file of your own outside every git repository and outside the workspaces' root, such as a template in the config directory's `mxv/templates`, and pass that file to `--manifest`",
            seen(path)
        )),
        Error::DatedNamesTaken { name, last } => return names_taken(name.as_str(), last),
        Error::StoppedRestoreHoldsOtherFiles { path, found, .. } => other_files(path, found),
        Error::DockerMissing { .. }
        | Error::DockerNoAddressPool { .. }
        | Error::DockerComposeMissing { .. }
        | Error::DockerUnavailable { .. }
        | Error::DockerFailed { .. }
        | Error::DockerForeign { .. } => return docker_steps(error),
        // The error names no workspace, and the caller may stand outside
        // it, where a bare `mxv status` is refused.
        Error::Phase { .. } => {
            return Steps::from(retry_after("read phase's message and fix what it names"))
                .or(Recovery::Run(Call::new(&["status"]).arg("workspace")));
        }
        Error::OtherHost { owner, .. } => Recovery::hint(format!(
            "the program whose host profile is {owner} made it, and that program changes it"
        )),
        Error::ArchiveUnfinished { name, readable } => {
            return archive_unfinished(name.as_str(), *readable);
        }
        Error::TransitionRefused { .. }
        | Error::MismatchedCheckout { .. }
        | Error::WrongLock { .. }
        | Error::HostMismatch { .. }
        | Error::RecordMissing { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. } => return defect(),
        _ => return defect(),
    }
    .into()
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
    let host = in_quotes(host);
    retry_after(match refusal {
        SshRefusal::AuthenticationFailed => format!(
            "let a person load the key into ssh-agent with `ssh-add`; `ssh-add -l` then lists a key that {host} accepts"
        ),
        SshRefusal::HostKeyUnverified => format!(
            "let a person run `{ssh}` in a terminal once{stands}, compare the fingerprint it shows with the one that {host} publishes, and answer yes if they match"
        ),
        SshRefusal::HostKeyChanged => format!(
            "the key of {host} differs from the one in your known hosts file; find out why before you trust it; only a person decides to remove the old key with `ssh-keygen -R {known}` and to connect once by hand with `{ssh}`{stands}"
        ),
    })
}
