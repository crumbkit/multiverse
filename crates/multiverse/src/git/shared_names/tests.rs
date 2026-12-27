//! The tests of names that differ only in letter case, and of a mirror whose
//! origin loses them.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{Held, gone_beside_another, listed, share_a_file};
use crate::backend::Backend as _;
use crate::error::Error;
use crate::git::Git;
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
        (&["refs/heads/feat/a", "refs/heads/feat/b"], false),
        (&["refs/heads/a/fix", "refs/heads/b/Fix"], false),
        (&["refs/heads/fix", "refs/tags/Fix"], false),
        (&[], false),
    ] {
        assert_eq!(share_a_file(names.iter().copied()), shared, "{names:?}");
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
        listed(dir, &["--git-dir=."], &["refs/".to_owned()])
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
