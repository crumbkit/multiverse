//! The tests of names that differ only in letter case, and of a mirror whose
//! origin loses them.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the log that a program of git writes"
)]

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::{Held, gone_beside_another, listed, share_a_file, without_shared};
use crate::backend::{Backend as _, RefHolder};
use crate::error::Error;
use crate::git::Git;
use crate::git::ssh::with_env;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::testing::{Fixture, by_person, fixture, git, push_branch, write};

#[test]
fn names_that_differ_only_in_letter_case_share_a_file() {
    for (names, shared) in [
        (&["refs/heads/Fix", "refs/heads/fix"][..], true),
        (
            &["refs/heads/\u{c9}t\u{e9}", "refs/heads/\u{e9}t\u{e9}"],
            true,
        ),
        (
            &["refs/heads/fix", "refs/tags/fix", "refs/heads/fix-2"],
            false,
        ),
        (&["refs/heads/Fix", "refs/heads/fix/a"], true),
        (&["refs/heads/fix/a", "refs/heads/Fix"], true),
        (&["refs/heads/Feat/a", "refs/heads/feat/b"], true),
        (&["refs/heads/a/B/c", "refs/heads/a/b/d"], true),
        (&["refs/heads/stra\u{df}e/b", "refs/heads/strasse/a"], true),
        (
            &["refs/heads/\u{3b1}\u{3c2}", "refs/heads/\u{3b1}\u{3c3}"],
            true,
        ),
        (
            &["refs/heads/caf\u{e9}/a", "refs/heads/cafe\u{301}/b"],
            true,
        ),
        (&["refs/heads/feat/a", "refs/heads/feat/b"], false),
        (&["refs/heads/a/fix", "refs/heads/b/Fix"], false),
        (&["refs/heads/fix", "refs/tags/Fix"], false),
        (&[], false),
    ] {
        assert_eq!(share_a_file(names.iter().copied()), shared, "{names:?}");
    }
}

#[test]
fn each_name_that_shares_a_file_with_another_is_left_out() {
    let held = |names: &[&str]| -> Vec<Held> {
        let held = |name: &&str| Held {
            object: String::new(),
            name: format!("refs/heads/{name}"),
        };
        names.iter().map(held).collect()
    };
    for (names, left) in [
        (&["Fix", "fix", "main"][..], &["main"][..]),
        (&["Fix", "fix/a", "fix-2"], &["fix-2"]),
        (&["Feat/a", "feat/b", "feat/c", "feature/a"], &["feature/a"]),
        (&["feat/a", "feat/b"], &["feat/a", "feat/b"]),
        (&["stra\u{df}e/b", "strasse/a", "main"], &["main"]),
        (&["\u{3b1}\u{3c2}", "\u{3b1}\u{3c3}", "main"], &["main"]),
        (&["caf\u{e9}/a", "cafe\u{301}/b", "main"], &["main"]),
        (&[], &[]),
    ] {
        assert_eq!(without_shared(held(names)), held(left), "{names:?}");
    }
}

#[test]
fn only_a_name_that_is_gone_and_stood_beside_another_is_deleted() {
    let held: Vec<Held> = ["Fix", "fix", "FIX", "gone", "main"]
        .map(|name| Held {
            object: String::new(),
            name: format!("refs/heads/{name}"),
        })
        .into();
    let gone = |kept: &[&str]| {
        let kept: HashSet<String> = kept.iter().map(|&name| name.to_owned()).collect();
        gone_beside_another(&held, &kept)
    };
    assert_eq!(
        gone(&["refs/heads/main", "refs/heads/fix"]),
        ["refs/heads/Fix", "refs/heads/FIX"]
    );
    assert_eq!(gone(&[]), Vec::<String>::new());
}

/// A mirror, its origin, and the commits that their references name.
struct Setup {
    fixture: Fixture,
    mirror: PathBuf,
    url: GitRemote,
    commits: [String; 3],
}

impl Setup {
    fn new() -> Self {
        let fixture = fixture();
        let main = git(&fixture.origin, &["rev-parse", "main"])
            .trim()
            .to_owned();
        let commits = [
            main,
            push_branch(&fixture, "one"),
            push_branch(&fixture, "two"),
        ];
        let mirror = fixture
            .dir
            .path()
            .canonicalize()
            .unwrap()
            .join("mirror.git");
        let url = RepoUrl::from_remote(&fixture.origin.display().to_string()).unwrap();
        Git.prepare_mirror(&mirror).unwrap();
        Git.fetch_mirror(&mirror, &by_person(&url), "main").unwrap();
        Self {
            fixture,
            mirror,
            url,
            commits,
        }
    }

    /// Makes `main` and `held` the references of `dir`, each with the index of
    /// its commit, in the one file where names that differ only in letter case
    /// stay apart on every file system.
    fn hold(&self, dir: &Path, held: &[(&str, usize)]) {
        for kind in ["heads", "tags"] {
            let dir = dir.join("refs").join(kind);
            fs::remove_dir_all(&dir).unwrap();
            fs::create_dir(&dir).unwrap();
        }
        let lines: String = [("heads/main", 0)]
            .iter()
            .chain(held)
            .map(|(name, commit)| format!("{} refs/{name}\n", self.commits[*commit]))
            .collect();
        write(dir.join("packed-refs"), lines);
    }

    fn names(&self, dir: &Path) -> Vec<String> {
        listed(
            dir,
            &["--git-dir=.", "-c", "core.precomposeunicode=false"],
            &["refs/".to_owned()],
        )
        .unwrap()
        .into_iter()
        .map(|held| format!("{} {}", held.object, held.name))
        .collect()
    }

    fn fetch(&self) -> Result<(), Error> {
        Git.fetch_mirror(&self.mirror, &by_person(&self.url), "main")
    }

    /// Returns the sentence of a fetch that fails.
    fn refused(&self) -> String {
        let error = self.fetch().unwrap_err();
        let Error::MirrorFetchFailed { message, .. } = error else {
            panic!("{error:?}");
        };
        message
    }
}

const TWINS: &[(&str, usize)] = &[("heads/Fix", 1), ("heads/fix", 2)];

#[test]
fn a_fetch_removes_every_name_that_the_origin_lost_and_no_other() {
    for (held, left) in [
        (TWINS, &[][..]),
        (TWINS, &[("heads/Fix", 1)]),
        (TWINS, &[("heads/fix", 1)]),
        (
            &[("heads/FIX", 0), ("heads/Fix", 1), ("heads/fix", 2)],
            &[("heads/fix", 2)],
        ),
        (&[("heads/FIX", 0), ("heads/Fix", 1), ("heads/fix", 2)], &[]),
        (
            &[
                ("heads/FIX", 0),
                ("heads/Fix", 1),
                ("heads/fIX", 1),
                ("heads/fix", 2),
            ],
            &[("heads/Fix", 1), ("heads/fix", 2)],
        ),
        (&[("tags/V1", 1), ("tags/v1", 2)], &[]),
        (&[("heads/stra\u{df}e", 1), ("heads/strasse", 2)], &[]),
        (
            &[("heads/\u{3b1}\u{3c2}", 1), ("heads/\u{3b1}\u{3c3}", 2)],
            &[("heads/\u{3b1}\u{3c3}", 2)],
        ),
        (&[("heads/caf\u{e9}", 1), ("heads/cafe\u{301}", 2)], &[]),
        (
            &[("heads/Fix", 1), ("heads/fix", 2), ("tags/Fix", 1)],
            &[("heads/other", 2), ("tags/Fix", 1)],
        ),
    ] {
        let setup = Setup::new();
        setup.hold(&setup.mirror, held);
        setup.hold(&setup.fixture.origin, left);
        for _ in 0..2 {
            setup.fetch().unwrap();
            assert_eq!(
                setup.names(&setup.mirror),
                setup.names(&setup.fixture.origin),
                "{held:?} {left:?}"
            );
        }
        for commit in &setup.commits {
            git(&setup.mirror, &["--git-dir=.", "cat-file", "-e", commit]);
        }
    }
}

/// mxv can die after it deleted one of the names and before the other.
#[test]
fn a_mirror_that_lost_one_name_before_a_kill_is_right_after_the_next_fetch() {
    let setup = Setup::new();
    setup.hold(&setup.mirror, &[("heads/fix", 2)]);
    setup.hold(&setup.fixture.origin, &[]);
    setup.fetch().unwrap();
    assert_eq!(
        setup.names(&setup.mirror),
        setup.names(&setup.fixture.origin)
    );
}

#[test]
fn an_origin_that_git_cannot_read_deletes_no_name() {
    let setup = Setup::new();
    setup.hold(&setup.mirror, TWINS);
    let before = setup.names(&setup.mirror);
    fs::remove_dir_all(&setup.fixture.origin).unwrap();
    let message = setup.refused();
    assert!(message.contains("has no repository"), "{message}");
    assert_eq!(setup.names(&setup.mirror), before);
}

/// Where the file system tells case apart, git prunes every name itself.
#[test]
fn an_origin_that_lists_no_branch_deletes_no_name_after_a_failed_fetch() {
    let setup = Setup::new();
    setup.hold(&setup.mirror, TWINS);
    let before = setup.names(&setup.mirror);
    write(setup.fixture.origin.join("packed-refs"), "");
    fs::remove_dir_all(setup.fixture.origin.join("refs/heads")).unwrap();
    fs::create_dir(setup.fixture.origin.join("refs/heads")).unwrap();
    if setup.fetch().is_err() {
        assert_eq!(setup.names(&setup.mirror), before);
    }
}

#[test]
fn a_leftover_lock_file_keeps_its_own_message() {
    let setup = Setup::new();
    let lock = setup.mirror.join("refs/heads/fix.lock");
    for left in [&[][..], TWINS] {
        setup.hold(&setup.mirror, TWINS);
        // The origin moves `fix`, or loses both names.
        let moved: Vec<(&str, usize)> = left.iter().map(|(name, _)| (*name, 0)).collect();
        setup.hold(&setup.fixture.origin, &moved);
        write(&lock, "");
        let message = setup.refused();
        assert!(message.contains("lock file"), "{message}");
        assert!(lock.exists());
        let fix = format!("{} refs/heads/fix", setup.commits[2]);
        assert!(setup.names(&setup.mirror).contains(&fix), "{left:?}");
        fs::remove_file(&lock).unwrap();
    }
}

#[test]
fn a_fetch_that_succeeds_leaves_the_names_and_commits_of_the_origin() {
    let mut right = Vec::new();
    for (held, origin) in [
        (
            &[("heads/feat/b", 1)][..],
            &[("heads/Feat/a", 1), ("heads/feat/b", 2)][..],
        ),
        (&[("heads/fix", 1)], &[("heads/Fix", 1), ("heads/fix", 2)]),
        (&[("heads/fix", 1)], &[("heads/Fix", 2), ("heads/fix", 1)]),
        (&[("tags/v1/b", 1)], &[("tags/V1/a", 1), ("tags/v1/b", 2)]),
    ] {
        let setup = Setup::new();
        setup.hold(&setup.mirror, held);
        setup.hold(&setup.fixture.origin, origin);
        // git can refuse to write both names of a pair in one fetch.
        if setup.fetch().is_ok() {
            assert_eq!(
                setup.names(&setup.mirror),
                setup.names(&setup.fixture.origin),
                "{held:?} {origin:?}"
            );
            right.push(held[0].0);
        }
    }
    assert_eq!(right.first(), Some(&"heads/feat/b"), "{right:?}");
}

#[test]
fn a_mirror_holds_each_name_in_the_unicode_form_of_the_origin() {
    let setup = Setup::new();
    let [composed, decomposed] = ["caf\u{e9}", "cafe\u{301}"];
    let names = |commit| {
        [
            (format!("heads/{decomposed}"), commit),
            (format!("heads/{composed}-2"), 1),
            (format!("tags/{decomposed}"), commit),
        ]
    };
    for (commit, fetches) in [(1, 1), (1, 2), (2, 3)] {
        let names = names(commit);
        let held: Vec<(&str, usize)> = names
            .iter()
            .map(|(name, at)| (name.as_str(), *at))
            .collect();
        setup.hold(&setup.fixture.origin, &held);
        let (fetched, count) = fetched_with_wrong_names(&setup, 0);
        fetched.unwrap();
        assert_eq!(count, fetches);
        assert_eq!(
            setup.names(&setup.mirror),
            setup.names(&setup.fixture.origin)
        );
    }
    // The default branch of the mirror is found under such a name too.
    let from = by_person(&setup.url);
    Git.fetch_mirror(&setup.mirror, &from, decomposed).unwrap();
    let default = Git.mirror_default(&setup.mirror).unwrap();
    assert_eq!(default.as_deref(), Some(decomposed));
}

#[test]
fn each_name_of_a_fetched_mirror_gives_the_commit_of_the_origin() {
    let setup = Setup::new();
    for (name, commit) in [("heads/Main", 1), ("heads/MAIN", 2)] {
        setup.hold(&setup.fixture.origin, &[(name, commit)]);
        setup.fetch().unwrap();
        for (name, commit) in [("heads/main", 0), (name, commit)] {
            let holder = RefHolder::Mirror(&setup.mirror);
            let found = Git.resolve_commit(holder, &format!("refs/{name}")).unwrap();
            assert_eq!(found.as_ref(), Some(&setup.commits[commit]), "{name}");
        }
    }
}

/// Fetches with a git that points `feat/b` of the mirror at the first commit
/// after each of its first `wrong` fetches, and returns the outcome with the
/// number of fetches.
fn fetched_with_wrong_names(setup: &Setup, wrong: usize) -> (Result<(), Error>, usize) {
    let root = setup.fixture.dir.path();
    let (bin, log) = (root.join("bin"), root.join("fetches"));
    fs::create_dir_all(&bin).unwrap();
    if !log.exists() {
        write(&log, "");
    }
    write(
        bin.join("git"),
        format!(
            r#"#!/bin/sh
PATH="${{PATH#*:}}"
case " $* " in
*' +refs/heads/*:refs/heads/* '*)
  git "$@" || exit
  echo fetched >> '{log}'
  [ "$(wc -l < '{log}')" -gt {wrong} ] ||
    git --git-dir='{mirror}' update-ref refs/heads/feat/b {commit}
  exit 0
  ;;
esac
exec git "$@"
"#,
            log = log.display(),
            mirror = setup.mirror.display(),
            commit = setup.commits[0],
        ),
    );
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let fetched = with_env(&[("PATH", path.as_str())], || setup.fetch());
    let fetches = fs::read_to_string(&log).unwrap().lines().count();
    (fetched, fetches)
}

#[test]
fn a_mirror_that_differs_from_what_the_origin_reported_is_fetched_once_more() {
    let setup = Setup::new();
    setup.hold(&setup.fixture.origin, &[("heads/feat/b", 2)]);
    let (fetched, fetches) = fetched_with_wrong_names(&setup, 1);
    fetched.unwrap();
    assert_eq!(fetches, 2);
    assert_eq!(
        setup.names(&setup.mirror),
        setup.names(&setup.fixture.origin)
    );
}

#[test]
fn a_mirror_that_differs_after_two_fetches_fails_the_fetch() {
    let setup = Setup::new();
    setup.hold(&setup.fixture.origin, &[("heads/feat/b", 2)]);
    let (fetched, fetches) = fetched_with_wrong_names(&setup, 2);
    let error = fetched.unwrap_err().to_string();
    assert!(error.contains("still differ from those that"), "{error}");
    assert_eq!(fetches, 2);
}

#[test]
fn a_mirror_with_the_names_of_the_origin_is_fetched_once() {
    let setup = Setup::new();
    setup.hold(&setup.mirror, TWINS);
    setup.hold(&setup.fixture.origin, TWINS);
    let (fetched, fetches) = fetched_with_wrong_names(&setup, 0);
    fetched.unwrap();
    assert_eq!(fetches, 1);
}

#[test]
fn a_mirror_loses_a_branch_that_the_origin_lost_also_when_git_prunes_nothing_itself() {
    let setup = Setup::new();
    setup.hold(&setup.mirror, &[("heads/gone", 1), ("tags/gone", 2)]);
    setup.hold(&setup.fixture.origin, &[]);
    // The person's own config can make each fetch prune.
    for key in ["fetch.prune", "fetch.pruneTags"] {
        git(&setup.mirror, &["config", key, "false"]);
    }
    let (fetched, fetches) = fetched_with_wrong_names(&setup, 0);
    fetched.unwrap();
    assert_eq!(fetches, 1);
    assert_eq!(
        setup.names(&setup.mirror),
        setup.names(&setup.fixture.origin)
    );
}
