use std::ffi::OsStr;
use std::path::Path;

use super::{REPOSITORY_VARIABLES, git_command, with_env};
use crate::error::{Error, SshRefusal};
use crate::git::Reads;

const ORIGIN: &str = "ssh://git@example.invalid/acme/app.git";

/// Returns the refusal that ssh reported in `stderr` for the repository
/// origin `url`.
fn refused(url: &str, stderr: &str) -> Option<Error> {
    let url = crate::RepoUrl::from_remote(url).unwrap();
    super::refused(url.url(), super::refusal(stderr)?)
}

#[test]
fn a_permission_denied_line_from_ssh_is_an_authentication_failure() {
    let stderr = "git@example.invalid: Permission denied (publickey).\n\
                  fatal: Could not read from remote repository.\n\n\
                  Please make sure you have the correct access rights\n\
                  and the repository exists.\n";
    let error = refused(ORIGIN, stderr).unwrap();
    assert_eq!(error.ssh_host(), Some("example.invalid"));
    let Error::SshRefused {
        remote,
        login,
        port,
        refusal,
        message,
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(refusal, SshRefusal::AuthenticationFailed);
    assert_eq!(remote.to_string(), ORIGIN);
    assert_eq!(login, "git@example.invalid");
    assert_eq!(port, None);
    assert_eq!(message, "Permission denied.");
}

#[test]
fn a_host_key_verification_line_is_an_unverified_host_key() {
    let stderr = "Host key verification failed.\r\n\
                  fatal: Could not read from remote repository.\n";
    let error = refused("deploy@Git.Example.com:team/app.git", stderr).unwrap();
    let Error::SshRefused {
        login,
        refusal,
        message,
        ..
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(refusal, SshRefusal::HostKeyUnverified);
    assert_eq!(login, "deploy@git.example.com");
    assert_eq!(message, "Host key verification failed.");
}

#[test]
fn a_changed_host_key_warning_is_a_changed_host_key_and_not_an_unverified_one() {
    let stderr = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
                  @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
                  @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
                  IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\n\
                  Host key for [git.example.com]:2222 has changed and you have requested strict checking.\n\
                  Host key verification failed.\n\
                  fatal: Could not read from remote repository.\n";
    let error = refused("ssh://git@git.example.com:2222/team/app.git", stderr).unwrap();
    assert_eq!(error.ssh_host(), Some("git.example.com"));
    let Error::SshRefused {
        port,
        refusal,
        message,
        ..
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(refusal, SshRefusal::HostKeyChanged);
    assert_eq!(port, Some(2222));
    assert_eq!(message, "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!");
}

#[test]
fn a_fetch_failure_without_an_ssh_line_is_not_an_ssh_refusal() {
    let stderr = "ssh: Could not resolve hostname example.invalid: nodename nor servname provided, or not known\n\
                  fatal: Could not read from remote repository.\n";
    assert!(refused(ORIGIN, stderr).is_none());
}

#[test]
fn an_ssh_line_from_a_remote_that_is_not_ssh_is_not_an_ssh_refusal() {
    let stderr = "remote: Permission denied (publickey).\n\
                  fatal: unable to access 'https://example.invalid/acme/app.git/': The requested URL returned error: 403\n";
    assert!(refused("https://example.invalid/acme/app.git", stderr).is_none());
    assert!(refused("/srv/git/app.git", "Host key verification failed.\n").is_none());
    assert!(refused("file:///srv/git/app.git", "Host key verification failed.\n").is_none());
}

#[test]
fn an_ssh_refusal_keeps_the_user_of_the_remote_and_drops_its_password() {
    let error = refused(
        "ssh://git:hunter2@example.invalid/acme/app.git",
        "Host key verification failed.\n",
    )
    .unwrap();
    let Error::SshRefused { remote, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(remote.to_string(), ORIGIN);
}

#[test]
fn every_git_command_carries_the_settings_that_stop_ssh_asking() {
    let command = git_command(Path::new("/srv/app"));
    let envs: Vec<(&OsStr, Option<&OsStr>)> = command.get_envs().collect();
    for (name, value) in [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("SSH_ASKPASS_REQUIRE", "force"),
        ("SSH_ASKPASS", "false"),
        ("LC_ALL", "C"),
    ] {
        assert!(
            envs.contains(&(OsStr::new(name), Some(OsStr::new(value)))),
            "{name}={value} is missing from {envs:?}"
        );
    }
    assert_eq!(command.get_program(), "git");
    let args: Vec<&OsStr> = command.get_args().collect();
    assert_eq!(args, [OsStr::new("-C"), OsStr::new("/srv/app")]);
}

#[test]
fn a_read_that_decides_what_is_deleted_contacts_no_remote_and_reads_a_commits_own_parents() {
    let dir = Path::new("/srv/app");
    let entry = Path::new("/srv/app/library/.git");
    for (reads, named) in [
        (Reads::found_from(dir), None),
        (Reads::git_dir(dir), Some("--git-dir=.")),
        (Reads::entry(entry), Some("--git-dir=/srv/app/library/.git")),
    ] {
        let command = reads.command();
        let envs: Vec<(&OsStr, Option<&OsStr>)> = command.get_envs().collect();
        for (name, value) in [
            ("GIT_NO_LAZY_FETCH", "1"),
            ("GIT_ALLOW_PROTOCOL", ""),
            ("GIT_NO_REPLACE_OBJECTS", "1"),
            ("GIT_GRAFT_FILE", "/dev/null"),
        ] {
            assert!(
                envs.contains(&(OsStr::new(name), Some(OsStr::new(value)))),
                "{name}={value} is missing from {envs:?}"
            );
        }
        let args: Vec<&OsStr> = command.get_args().collect();
        let given = args
            .iter()
            .find(|arg| arg.to_string_lossy().starts_with("--git-dir"));
        assert_eq!(given.copied(), named.map(OsStr::new), "{args:?}");
    }
}

#[test]
fn no_variable_that_ties_git_to_a_repository_reaches_git_except_the_two_of_settings() {
    let printed = crate::testing::git(Path::new("/"), &["rev-parse", "--local-env-vars"]);
    let printed: Vec<(&str, &str)> = printed.lines().map(|name| (name, "x")).collect();
    let kept = ["GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT"];
    let command = with_env(&printed, || git_command(Path::new("/srv/app")));
    let reaches: Vec<&str> = printed
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| {
            command
                .get_envs()
                .any(|(set, value)| set == OsStr::new(name) && value.is_some())
        })
        .collect();
    assert_eq!(reaches, kept);
    // One that mxv's own environment holds is removed too.
    for name in REPOSITORY_VARIABLES {
        assert!(
            command
                .get_envs()
                .any(|(set, value)| set == OsStr::new(name) && value.is_none()),
            "{name}"
        );
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs the command that git_command returns, to see what git reads"
)]
fn a_setting_of_the_callers_environment_reaches_git() {
    let fixture = crate::testing::fixture();
    let variables = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "credential.helper"),
        ("GIT_CONFIG_VALUE_0", "own"),
        (
            "GIT_CONFIG_PARAMETERS",
            "'http.proxy'='http://proxy.invalid'",
        ),
    ];
    for (key, value) in [
        ("credential.helper", "own"),
        ("http.proxy", "http://proxy.invalid"),
    ] {
        let mut command = with_env(&variables, || git_command(&fixture.clone));
        let output = command.args(["config", "--get", key]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), value);
    }
}
