use super::{CAUSES, Cause, Failed, Proxy};
use crate::backend::Backend as _;
use crate::error::{Error, SshRefusal};
use crate::git::{Git, ssh};
use crate::repo_url::{GitRemote, RepoUrl};
use crate::testing::{FakeSsh, by_person, fake_ssh, fixture, git, write};

/// Returns the failure of a fetch in which git, ssh and the server together
/// wrote `stderr`.
fn failed(stderr: &str) -> Failed {
    Failed {
        code: Some(128),
        signal: None,
        refusal: ssh::refusal(stderr),
        cause: Cause::of(stderr),
        proxied: super::proxied(stderr),
        proxy: None,
    }
}

/// Returns what mxv says when a fetch from `url` fails and git, ssh and the
/// server together wrote `stderr`.
fn said(url: Option<&str>, stderr: &str) -> Error {
    let url = url.map(|url| RepoUrl::from_remote(url).unwrap());
    let failed = failed(stderr);
    failed.about(url.as_ref().map(GitRemote::url), |message| {
        Error::CommandFailed {
            operation: "fetch origin",
            dir: "/srv/app".into(),
            code: failed.code,
            message,
        }
    })
}

#[test]
fn a_failed_fetch_names_the_host_and_the_cause_in_words_of_mxv() {
    for (stderr, sentence) in [
        (
            "fatal: Unable to create '/srv/app/.git/shallow.lock': File exists.",
            "git found a lock file held by another git command or left behind; when `pgrep -l git` lists no other git command, remove the file ending in .lock below the directory that the error names",
        ),
        (
            "error: cannot lock ref 'refs/remotes/origin/main': is at 5e1c309dae7f45e0f39b1bf3ac3cd9db12e7d689 but expected 557db03de997c86a4a028e1ebd3a1ceb225be238",
            "git found its copy of a branch of example.invalid at another commit than it expected; either another git command fetched at the same time, and the next fetch works, or two branches of example.invalid have names that differ only in letter case, which the file system of this repository cannot keep apart",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': Could not resolve host: example.invalid",
            "git could not find example.invalid by its name",
        ),
        (
            "fatal: unable to look up example.invalid (port 9418) (nodename nor servname provided)",
            "git could not find example.invalid by its name",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': Failed to connect to example.invalid port 443 after 0 ms: Couldn't connect to server",
            "git could not connect to example.invalid",
        ),
        (
            "ssh: connect to host example.invalid port 22: Operation timed out",
            "example.invalid did not answer before git or ssh timed out",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': SSL certificate problem: self signed certificate",
            "git could not make a secure connection to example.invalid",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': error:1404B42E:SSL routines:ST_CONNECT:tlsv1 alert protocol version",
            "git could not make a secure connection to example.invalid",
        ),
        (
            "fatal: could not read Username for 'https://example.invalid': terminal prompts disabled",
            "example.invalid refused the sign-in details, or git does not have the sign-in details it needs; for an http or https origin, set them up in git's credential helper; for an ssh origin, run `ssh -G <HOST>` with the host of example.invalid to see which agent ssh uses, check that this agent is unlocked and holds a key that example.invalid accepts, and approve the agent's prompt if it shows one",
        ),
        (
            "remote: Repository not found.\nfatal: repository 'https://example.invalid/a/' not found",
            "example.invalid has no repository at this address that git may read; check the origin's address, and that your account on example.invalid may read the repository",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': The requested URL returned error: 503",
            "example.invalid reported an error on its side",
        ),
        (
            "fatal: something that no version of git says today",
            "git could not read from example.invalid for a reason that mxv does not recognise. mxv does not print git's text, because it can hold sign-in details",
        ),
    ] {
        let Error::CommandFailed { message, .. } =
            said(Some("https://example.invalid/acme/app"), stderr)
        else {
            panic!("{stderr}");
        };
        assert_eq!(message, sentence, "{stderr}");
    }
}

#[test]
fn only_the_whole_line_about_a_reference_says_that_it_moved() {
    let moved =
        "error: cannot lock ref 'refs/remotes/origin/main': is at 5e1c309d but expected 557db03d";
    assert!(failed(moved).found_a_moved_reference());
    assert!(failed(&format!("From /srv/app\n{moved}\n")).found_a_moved_reference());
    for other in [
        "protocol 2 found, but expected 1; Permission denied (publickey).",
        "protocol 2 found, but expected 1",
        "fatal: read 3 bytes of object data, but expected 4 bytes",
        "error: cannot lock ref 'refs/remotes/origin/x': unable to resolve reference 'refs/remotes/origin/x'",
        "error: cannot lock ref 'refs/remotes/origin/x': reference already exists\nremote: is at 2 but expected 3",
        &format!("remote: {moved}"),
        &format!("{moved}\ngit@example.invalid: Permission denied (publickey)."),
    ] {
        assert!(!failed(other).found_a_moved_reference(), "{other}");
    }
}

/// The text is what OpenSSH 10.3 and git print for made-up passwords: ssh
/// doubles a backslash, writes a byte that is not ASCII as its number, and
/// names the host of its own configuration. The password, or its login, is
/// not always in the URL that mxv read.
#[test]
fn a_failed_fetch_prints_no_part_of_a_password_whatever_git_and_ssh_print() {
    for (url, stderr) in [
        (
            Some("ssh://CORP\\jane:pl4nt%20t41l@example.invalid/a/b"),
            "CORP\\\\jane:pl4nt t41l@example.invalid: Permission denied (publickey).",
        ),
        (
            Some("ssh://jos%C3%A9:pl4nt%20t41l@example.invalid/a/b"),
            "jos\\303\\251:pl4nt t41l@example.invalid: Permission denied (publickey).",
        ),
        (
            Some("ssh://git:pl4nt%20%C3%A9%20t41l@[::1]:2222/a/b"),
            "git:pl4nt \\303\\251 t41l@::1: Permission denied (publickey).",
        ),
        (
            Some("ssh://alias.invalid/a/b"),
            "u:pl4nt t41l@example.invalid: Permission denied (publickey).",
        ),
        (
            Some("https://example.invalid/a/b"),
            "u:pl4nt t41l@example.invalid: Permission denied (publickey).",
        ),
        (
            Some("git://[::1]/a/b"),
            "fatal: unable to look up u:pl4nt\u{1}t41l@::1 (port 9418)",
        ),
        (
            None,
            "fatal: unable to access 'https://u:pl4nt/t41l@127.0.0.1:9/a/b/': no",
        ),
        (
            None,
            "fatal: unable to access 'https://127.0.0.1:9/a?private_token=pl4nt': no",
        ),
    ] {
        let error = said(url, stderr);
        for printed in [error.to_string(), format!("{error:?}")] {
            for part in ["pl4nt", "t41l", "303"] {
                assert!(!printed.contains(part), "{stderr}: {printed}");
            }
        }
    }
}

#[test]
fn a_password_that_is_a_word_of_a_refusal_leaves_the_kind_of_the_refusal() {
    let error = said(
        Some("ssh://git:denied@example.invalid/acme/app"),
        "git:denied@example.invalid: Permission denied (publickey).",
    );
    let Error::SshRefused { refusal, login, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(refusal, SshRefusal::AuthenticationFailed);
    assert_eq!(login, "git@example.invalid");
}

#[test]
fn each_word_of_a_cause_is_in_lower_case_and_names_that_cause() {
    for (cause, words) in CAUSES {
        for word in words {
            assert_eq!(*word, word.to_ascii_lowercase());
            assert_eq!(Cause::of(word), cause, "{word}");
        }
    }
}

/// User information, hosts and ports that the forms below combine. Some
/// make git contact another host than the last one that the text names.
const USERS: [&str; 22] = [
    "",
    "git@",
    "first.last%40corp.invalid@",
    "first.last@corp.invalid@",
    "a;id@",
    "CORP\\jane@",
    "jos%C3%A9@",
    "a%20b@",
    "git:s3cret@",
    "git%3As3cret@",
    "git:s3@cr%20et@",
    "git:22@",
    "git:@",
    ":s3cret@",
    "other.invalid%2Fx@",
    "other.invalid%2fx:s3cret@",
    "git:s3%2Fcret@",
    "[other.invalid]@",
    "git@[other.invalid]@",
    "git%40%5Bother.invalid%5D@",
    "%5Bother.invalid%5D@",
    "git:s3]cr[et@",
];
const HOSTS: [&str; 10] = [
    "example.invalid",
    "EXAMPLE.invalid",
    "build_host-1",
    "[::1]",
    "[::ffff:127.0.0.1]",
    "[ab:22]",
    "[example.invalid]",
    "ex%61mple.invalid",
    "other.invalid%2Fx.example.invalid",
    "a%20b.invalid",
];
const PORTS: [&str; 5] = ["", ":22", ":2222", ":022", ":99999"];
const PATHS: [&str; 3] = ["acme/app", "acme/a%2Fb", "a%40%5Bother.invalid%5D/b"];

/// Returns the host and the port that the last run of `ssh` was given, or
/// `None` when git did not run it.
fn given_to_ssh(ssh: &FakeSsh) -> Option<(String, Option<String>)> {
    let logged = ssh.logged();
    let line = logged
        .lines()
        .rfind(|line| line.starts_with("args: ") && line.contains(" git-upload-pack "))?;
    let (_, words) = line.split_once("SendEnv=GIT_PROTOCOL ")?;
    let (words, _) = words.split_once(" git-upload-pack ")?;
    let (port, login) = match words.strip_prefix("-p ") {
        Some(rest) => {
            let (port, login) = rest.split_once(' ')?;
            (Some(port.to_owned()), login)
        }
        None => (None, words),
    };
    // ssh takes the text after the last `@` as the host.
    let host = login.rsplit_once('@').map_or(login, |(_, host)| host);
    Some((host.to_owned(), port))
}

#[test]
fn the_host_that_mxv_shows_is_the_host_that_git_gives_to_ssh() {
    let fixture = fixture();
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let mut texts = Vec::new();
    for user in USERS {
        for host in HOSTS {
            for path in PATHS {
                texts.push(format!("{user}{host}:{path}"));
                for port in PORTS {
                    texts.push(format!("ssh://{user}{host}{port}/{path}"));
                }
            }
            texts.push(format!("git+ssh://{user}{host}/acme/app"));
            texts.push(format!("ssh+git://{user}{host}:2222/acme/app"));
        }
    }
    let mut compared = 0;
    for text in &texts {
        let Ok(remote) = RepoUrl::from_remote(text) else {
            assert!(RepoUrl::parse(text).is_err(), "{text}");
            continue;
        };
        let RepoUrl::Remote { host, port, .. } = remote.url() else {
            panic!("{text} is read as a path");
        };
        let dir = tempfile::tempdir().unwrap();
        let ssh = fake_ssh(dir.path(), &fixture.origin);
        let command = ssh.command("deny");
        git(
            &mirror,
            &["--git-dir=.", "config", "core.sshCommand", &command],
        );
        Git.fetch_mirror(&mirror, &by_person(&remote), "main")
            .unwrap_err();
        let shown = host.trim_matches(['[', ']']).to_owned();
        assert_eq!(
            given_to_ssh(&ssh),
            Some((shown, port.clone())),
            "{text}\n{}",
            ssh.logged()
        );
        compared += 1;
    }
    assert!(compared > 100, "only {compared} forms are accepted");
}

#[test]
fn the_host_that_mxv_shows_is_the_host_that_git_gives_to_a_git_proxy() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = fixture();
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let proxy = fixture.dir.path().join("proxy");
    let log = fixture.dir.path().join("proxy.log");
    write(
        &proxy,
        format!("#!/bin/sh\necho \"$1\" > '{}'\n", log.display()),
    );
    std::fs::set_permissions(&proxy, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &mirror,
        &[
            "--git-dir=.",
            "config",
            "core.gitProxy",
            &proxy.to_string_lossy(),
        ],
    );
    let mut compared = 0;
    for user in USERS {
        for host in HOSTS {
            for port in ["", ":9418"] {
                let text = format!("git://{user}{host}{port}/acme/app");
                let Ok(remote) = RepoUrl::from_remote(&text) else {
                    continue;
                };
                // git reads a `git://` URL's user information as a part of
                // its host, so mxv takes none.
                assert!(user.is_empty(), "{text} is taken");
                let RepoUrl::Remote { host, .. } = remote.url() else {
                    panic!("{text} is read as a path");
                };
                write(&log, "");
                Git.fetch_mirror(&mirror, &by_person(&remote), "main")
                    .unwrap_err();
                let given = crate::store::read_to_string(&log).unwrap();
                let given = given.trim_end();
                let given = given.rsplit_once('@').map_or(given, |(_, host)| host);
                assert_eq!(given, host.trim_matches(['[', ']']), "{text}");
                compared += 1;
            }
        }
    }
    assert!(compared >= 10, "only {compared} forms are accepted");
}

/// Returns the message of a fetch from `url` that failed with `stderr`,
/// when git's settings name the proxy `proxy` for the origin.
fn said_through(url: &str, stderr: &str, proxy: &str) -> String {
    let url = RepoUrl::from_remote(url).unwrap();
    let failed = Failed {
        code: Some(128),
        signal: None,
        refusal: None,
        cause: Cause::of(stderr),
        proxied: super::proxied(stderr),
        proxy: None,
    }
    .through(Some(Proxy::named(proxy)));
    let Error::CommandFailed { message, .. } =
        failed.about(Some(GitRemote::url(&url)), |message| Error::CommandFailed {
            operation: "fetch origin",
            dir: "/srv/app".into(),
            code: failed.code,
            message,
        })
    else {
        panic!("a fetch fails with CommandFailed");
    };
    message
}

#[test]
fn a_host_that_git_could_not_find_is_the_proxy_only_when_curl_says_so() {
    for (stderr, sentence) in [
        (
            "fatal: unable to access 'https://example.invalid/a/': Could not resolve host: example.invalid",
            "git could not find example.invalid by its name",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': Could not resolve proxy: proxy.invalid",
            "git could not find the proxy \"proxy.invalid:8080\" that git's settings name for example.invalid by its name",
        ),
        (
            "fatal: unable to access 'https://example.invalid/a/': Failed to connect to proxy.invalid port 8080: Connection refused",
            "git could not connect to the proxy \"proxy.invalid:8080\" that git's settings name for example.invalid",
        ),
    ] {
        assert_eq!(
            said_through(
                "https://example.invalid/a.git",
                stderr,
                "http://proxy.invalid:8080"
            ),
            sentence
        );
    }
}
