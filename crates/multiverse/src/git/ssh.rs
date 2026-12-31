//! The environment that keeps git, and the ssh that git starts, from asking
//! a question, and the refusals of ssh that git's standard error names.
//!
//! mxv runs git for a person or an agent who may not be at the terminal,
//! so no git command may wait for an answer. `GIT_TERMINAL_PROMPT=0` stops
//! git's own prompt for an HTTPS user name or password. ssh opens the
//! terminal itself, so mxv also sets `SSH_ASKPASS_REQUIRE=force`, which
//! sends every question that ssh would ask, such as a key's passphrase or
//! whether to trust an unknown host key, to the program in `SSH_ASKPASS`,
//! and sets that program to `false`, which answers no question. ssh then
//! fails at once with exit status 255 where it would have waited.
//!
//! The variables leave the SSH command that the person chose in
//! `GIT_SSH_COMMAND`, `core.sshCommand` or `GIT_SSH` as they wrote it, and
//! they reach every ssh that git starts, including one that a
//! `ProxyCommand` starts. ssh has read `SSH_ASKPASS_REQUIRE` since
//! OpenSSH 8.4. An older ssh ignores it and may still wait, until the
//! fetch deadline ends git.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use super::GIT;
use crate::error::{Error, SshRefusal};
use crate::repo_url::{RepoUrl, decoded};

#[cfg(test)]
mod tests;

/// The variables that every git command gets, so that neither git nor ssh
/// waits for an answer, and git's messages are in English.
const QUIET: [(&str, &str); 4] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("SSH_ASKPASS_REQUIRE", "force"),
    ("SSH_ASKPASS", "false"),
    ("LC_ALL", "C"),
];

/// The variables that tie git to one repository, which no git command of the
/// backend gets from the caller. A git hook runs its programs with some of them
/// set. A command is about the directory that it names, so no variable may name
/// another repository, index, object store or commit graph for it.
///
/// `git rev-parse --local-env-vars` prints these, except `GIT_ATTR_SOURCE`, which
/// names a tree of one repository that git takes the attributes from, and
/// `GIT_REFERENCE_BACKEND`, which names the place of a repository's references.
/// It prints two more, which reach git:
/// `GIT_CONFIG_PARAMETERS` and `GIT_CONFIG_COUNT`. They hold the settings of
/// `git -c`, and of a machine or a CI job that configures git through its
/// environment, such as a credential helper, a proxy or an `insteadOf` rule,
/// which a fetch needs. They choose no repository, because git reads
/// `core.worktree` and `core.bare` only from the repository's own config while
/// it looks for one. A setting that hides work from `git status`, such as
/// `status.showUntrackedFiles`, is answered by the options of the command.
const REPOSITORY_VARIABLES: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_ATTR_SOURCE",
    "GIT_REFERENCE_BACKEND",
];

/// Returns the command `git -C <dir>`, with the caller's environment without
/// [`REPOSITORY_VARIABLES`], and with the variables of [`QUIET`] added. Every
/// git command of the backend starts here. A command that needs one of the
/// removed variables, such as `GIT_INDEX_FILE`, sets it afterwards.
pub(super) fn git_command(dir: &Path) -> Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/git/ssh.rs belongs to the module that starts processes (PROC-1)"
    )]
    let mut command = Command::new(GIT);
    command.arg("-C").arg(dir).envs(QUIET);
    #[cfg(test)]
    TEST_ENV.with_borrow(|variables| {
        command.envs(variables.iter().map(|(name, value)| (name, value)));
    });
    for name in REPOSITORY_VARIABLES {
        command.env_remove(name);
    }
    command
}

/// The variables that keep git away from the person's and the machine's config
/// files, from writing to the repository, from fetching an object that a partial
/// clone lacks, which would run the program that the repository's config names
/// for its remote, and from reading a replacement in place of an object.
const SEALED: [(&str, &str); 6] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
];

/// Returns the command `git -C <dir>` whose environment holds `env`, [`QUIET`]
/// and [`SEALED`] and nothing else, so no `GIT_` variable of the caller, such as
/// `GIT_DIR` or `GIT_CONFIG_COUNT`, reaches git.
pub(super) fn sealed_command(dir: &Path, env: &BTreeMap<String, String>) -> Command {
    let mut command = git_command(dir);
    command.env_clear().envs(env).envs(QUIET).envs(SEALED);
    command
}

#[cfg(test)]
thread_local! {
    /// The variables that a test adds to each git command that this thread
    /// starts, as a person's environment would hold them.
    static TEST_ENV: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps the person's and the system's configuration from each git command that
/// this thread starts from now on, so a test does not depend on the machine.
#[cfg(test)]
pub(crate) fn without_config_of_the_person() {
    let sealed = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ];
    TEST_ENV.set(
        sealed
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .to_vec(),
    );
}

/// Returns the variables that a test adds to each git command that this thread
/// starts, for [`take_env`] in a helper thread.
#[cfg(test)]
pub(crate) fn env_of_this_thread() -> Vec<(String, String)> {
    TEST_ENV.with_borrow(Clone::clone)
}

/// Adds `variables`, which [`env_of_this_thread`] returned in another thread,
/// to each git command that this thread starts from now on.
#[cfg(test)]
pub(crate) fn take_env(variables: &[(String, String)]) {
    TEST_ENV.set(variables.to_vec());
}

/// Runs `body` with `variables` added to each git command that it starts
/// on this thread, as when mxv's environment holds them, and returns what
/// `body` returns.
#[cfg(test)]
pub(crate) fn with_env<T>(variables: &[(&str, &str)], body: impl FnOnce() -> T) -> T {
    let added = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let before = TEST_ENV.replace(added);
    let result = body();
    TEST_ENV.set(before);
    result
}

/// The words that OpenSSH prints when it refuses, each with its refusal, in
/// the order that [`refusal`] looks for them. ssh prints both the warning
/// about a changed key and the line about a failed verification when a host
/// key changed, so the warning comes first.
const REFUSALS: [(&str, SshRefusal); 3] = [
    (
        "REMOTE HOST IDENTIFICATION HAS CHANGED",
        SshRefusal::HostKeyChanged,
    ),
    (
        "Host key verification failed.",
        SshRefusal::HostKeyUnverified,
    ),
    ("Permission denied (", SshRefusal::AuthenticationFailed),
];

/// The user, host and port of an SSH URL.
struct Target {
    /// The user name, if the URL names one, as ssh reads it.
    user: Option<String>,
    /// The host name in lower case.
    host: String,
    /// The port, when the URL names one other than 22.
    port: Option<u16>,
}

/// Returns the user, host and port of `url` when git reaches it over ssh:
/// a URL with the scheme `ssh`, `git+ssh` or `ssh+git`, or git's scp-like
/// form, such as `git@github.com:acme/app.git`. Returns `None` for any
/// other URL, such as `https://` or a local path.
fn target(url: &RepoUrl) -> Option<Target> {
    let RepoUrl::Remote {
        scheme,
        ssh_user,
        host,
        port,
        ..
    } = url
    else {
        return None;
    };
    let ssh = scheme.as_ref().is_none_or(|scheme| {
        let scheme = scheme.to_ascii_lowercase();
        matches!(scheme.as_str(), "ssh" | "git+ssh" | "ssh+git")
    });
    if !ssh {
        return None;
    }
    Some(Target {
        // git decodes a URL, and leaves the scp-like form as it is.
        user: ssh_user.as_deref().map(|user| match scheme {
            Some(_) => decoded(user),
            None => user.to_owned(),
        }),
        host: host.to_ascii_lowercase(),
        port: port
            .as_deref()
            .and_then(|port| port.parse().ok())
            .filter(|port| *port != 22),
    })
}

/// Returns the refusal that ssh reported in `stderr`, the standard error of
/// a failed fetch, or `None` when it holds none of the words of
/// [`REFUSALS`], such as when an older ssh words its refusal differently.
pub(super) fn refusal(stderr: &str) -> Option<SshRefusal> {
    REFUSALS
        .iter()
        .find(|(words, _)| stderr.contains(words))
        .map(|(_, refusal)| *refusal)
}

/// Returns the failure of a fetch from `url` that ssh refused with
/// `refusal`, or `None` when `url` is not an SSH URL. Its message is the
/// part of ssh's line that names no user, host or server.
pub(super) fn refused(url: &RepoUrl, refusal: SshRefusal) -> Option<Error> {
    let Target { user, host, port } = target(url)?;
    let login = user.map_or_else(|| host.clone(), |user| format!("{user}@{host}"));
    let message = match refusal {
        SshRefusal::AuthenticationFailed => "Permission denied.",
        SshRefusal::HostKeyUnverified => "Host key verification failed.",
        SshRefusal::HostKeyChanged => "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!",
    };
    Some(Error::SshRefused {
        remote: Box::new(url.clone()),
        login,
        port,
        refusal,
        message: message.to_owned(),
    })
}
