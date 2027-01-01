//! Tests of a fetch in a clone that another git command fetches in at the
//! same time.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the log that a hook of git writes"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use crate::backend::{Backend as _, OriginReport};
use crate::error::Error;
use crate::git::Git;
use crate::git::ssh::with_env;
use crate::testing::{Fixture, advance_origin, fixture, git, write};

/// Fetches in the clone of `fixture` while another `git fetch` runs in it,
/// and returns the result with how many fetches of mxv got commits from the
/// origin.
///
/// git runs the hook when it packs the commits that a fetch asked for. The
/// fetch has then read which commit its copy of `main` is at, and has not
/// moved it yet, so the other fetch moves it first. After each of the first
/// `pushes` such fetches the origin gets one more commit, so the next fetch
/// has something to move too.
fn fetch_beside_another(fixture: &Fixture, pushes: usize) -> (Result<OriginReport, Error>, usize) {
    let root = fixture.dir.path().canonicalize().unwrap();
    let (hook, log) = (root.join("hook"), root.join("log"));
    write(
        &hook,
        format!(
            r#"#!/bin/sh
if [ -z "$BESIDE" ]; then
  (
    unset GIT_DIR GIT_PROTOCOL
    export BESIDE=1
    echo fetched >> '{log}'
    git -C '{clone}' fetch --quiet origin
    if [ "$(wc -l < '{log}')" -le {pushes} ]; then
      git -C '{other}' commit --quiet --allow-empty -m Again
      git -C '{other}' push --quiet origin main
    fi
  ) > /dev/null 2>&1
fi
exec "$@"
"#,
            log = log.display(),
            clone = fixture.clone.display(),
            other = root.join("other").display(),
        ),
    );
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let config = root.join("person.gitconfig");
    write(
        &config,
        format!(
            "[uploadpack]\n\tpackObjectsHook = {}\n[user]\n\tname = Test\n\temail = test@example.invalid\n",
            hook.display()
        ),
    );
    let config = config.display().to_string();
    let fetched = with_env(
        &[
            ("GIT_CONFIG_GLOBAL", config.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ],
        || Git.fetch(&fixture.clone),
    );
    let fetches = fs::read_to_string(&log).unwrap().lines().count();
    (fetched, fetches)
}

#[test]
fn a_fetch_succeeds_when_another_fetch_moves_the_same_branch_meanwhile() {
    let fixture = fixture();
    let commit = advance_origin(&fixture);

    let (fetched, fetches) = fetch_beside_another(&fixture, 0);

    fetched.unwrap();
    assert_eq!(fetches, 1);
    let main = git(&fixture.clone, &["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(main.trim(), commit);
}

#[test]
fn a_fetch_that_another_fetch_overtakes_twice_fails_and_names_the_cause() {
    let fixture = fixture();
    advance_origin(&fixture);

    let (fetched, fetches) = fetch_beside_another(&fixture, 5);

    let Error::CommandFailed { message, .. } = fetched.unwrap_err() else {
        panic!("the fetch failed in another way");
    };
    assert_eq!(fetches, 2);
    assert_eq!(
        message,
        "git found its copy of a branch of the origin at another commit than it expected; either another git command fetched at the same time, and the next fetch works, or two branches of the origin have names that differ only in letter case, which the file system of this repository cannot keep apart"
    );
}
