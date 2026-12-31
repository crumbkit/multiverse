//! The tests of a clone's copies of its mirror's heads and tags.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the log that a program of git writes"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use tempfile::TempDir;

use super::copy_mirror_refs;
use crate::error::Error;
use crate::git::shared_names::listed;
use crate::git::ssh::with_env;
use crate::git::unpushed::unpushed_commits;
use crate::host::Host;
use crate::testing::{git, write};

/// A bare mirror that holds the commits A, B and C, and a clone of it that
/// borrows its objects.
struct Setup {
    dir: TempDir,
    commits: [String; 3],
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        git(&root, &["init", "--quiet", "--initial-branch=main", "seed"]);
        let commits = ["A", "B", "C"].map(|name| {
            let seed = root.join("seed");
            git(&seed, &["commit", "--quiet", "--allow-empty", "-m", name]);
            git(&seed, &["rev-parse", "HEAD"]).trim().to_owned()
        });
        git(&root, &["clone", "--quiet", "--bare", "seed", "mirror"]);
        let setup = Self { dir, commits };
        setup.hold(&[("heads/main", 0)]);
        git(&root, &["clone", "--quiet", "--shared", "mirror", "clone"]);
        setup
    }

    fn mirror(&self) -> PathBuf {
        self.dir.path().join("mirror")
    }

    fn clone(&self) -> PathBuf {
        self.dir.path().join("clone")
    }

    /// Makes `held` the references of the mirror, each with the index of its
    /// commit. They stand in one file, where names that differ only in letter
    /// case stay apart on every file system.
    fn hold(&self, held: &[(&str, usize)]) {
        for kind in ["heads", "tags"] {
            let dir = self.mirror().join("refs").join(kind);
            fs::remove_dir_all(&dir).unwrap();
            fs::create_dir(&dir).unwrap();
        }
        write(self.mirror().join("packed-refs"), self.packed(held));
    }

    /// Returns the text of a file of packed references that holds `held`.
    fn packed(&self, held: &[(&str, usize)]) -> String {
        held.iter()
            .map(|(name, commit)| format!("{} refs/{name}\n", self.commits[*commit]))
            .collect()
    }

    /// Copies the references, and checks that the copies name exactly the
    /// commits that the mirror holds.
    fn copied(&self) {
        copy_mirror_refs(&self.clone(), &Host::mxv()).unwrap();
        self.assert_copied();
    }

    /// Checks that the copies name exactly the commits that the mirror holds.
    fn assert_copied(&self) {
        let objects = |dir: &PathBuf, options: &[&str], prefix: &str| {
            let mut objects: Vec<String> = listed(dir, options, &[prefix.to_owned()])
                .unwrap()
                .into_iter()
                .map(|held| held.object)
                .collect();
            objects.sort_unstable();
            objects.dedup();
            objects
        };
        assert_eq!(
            objects(&self.clone(), &[], "refs/mxv/origin/"),
            objects(&self.mirror(), &["--git-dir=."], "refs/")
        );
    }

    /// Returns every reference of the clone outside mxv's own namespace.
    fn own(&self) -> Vec<String> {
        listed(&self.clone(), &[], &["refs/".to_owned()])
            .unwrap()
            .into_iter()
            .filter(|held| !held.name.starts_with("refs/mxv/"))
            .map(|held| format!("{} {}", held.object, held.name))
            .collect()
    }
}

const TWINS: &[(&str, usize)] = &[("heads/main", 0), ("heads/Fix", 1), ("heads/fix", 2)];

#[test]
fn two_names_that_differ_only_in_letter_case_are_copied_again_and_again() {
    let setup = Setup::new();
    let before = setup.own();
    setup.hold(TWINS);
    for _ in 0..3 {
        setup.copied();
    }
    // origin moves both, and then gives one up.
    setup.hold(&[("heads/main", 0), ("heads/Fix", 2), ("heads/fix", 0)]);
    setup.copied();
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1)]);
    setup.copied();
    setup.hold(&[("heads/main", 0), ("tags/V1", 1), ("tags/v1", 2)]);
    setup.copied();
    assert_eq!(setup.own(), before);
}

#[test]
fn copies_under_their_own_names_give_way_to_copies_by_commit_and_come_back() {
    let setup = Setup::new();
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1), ("tags/v1", 1)]);
    setup.copied();
    setup.hold(&[("heads/main", 0), ("heads/Fix", 2), ("heads/fix", 0)]);
    setup.copied();
    setup.hold(&[("heads/main", 0), ("heads/fix", 2)]);
    setup.copied();
    let names: Vec<String> = listed(&setup.clone(), &[], &["refs/mxv/origin/".to_owned()])
        .unwrap()
        .into_iter()
        .map(|held| held.name)
        .collect();
    assert_eq!(
        names,
        ["refs/mxv/origin/heads/fix", "refs/mxv/origin/heads/main"]
    );
}

/// A Mac needs a file for the copy of `Fix` and a directory for that of
/// `fix/a`, at one place.
#[test]
fn a_name_that_is_the_directory_of_another_but_for_letter_case_is_copied_and_counted() {
    let setup = Setup::new();
    let clone = setup.clone();
    git(
        &clone,
        &["checkout", "--quiet", "-b", "work", &setup.commits[2]],
    );
    let unpushed = || unpushed_commits(&clone, &Host::mxv()).unwrap();
    // The first copy has one of the names, under its own name.
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1)]);
    setup.copied();
    assert_eq!(unpushed(), [setup.commits[2].clone()]);
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1), ("heads/fix/a", 2)]);
    for _ in 0..3 {
        setup.copied();
        assert_eq!(unpushed(), Vec::<String>::new());
    }
    git(&clone, &["commit", "--quiet", "--allow-empty", "-m", "Own"]);
    let own = git(&clone, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(unpushed(), [own]);
}

/// An archive takes the person's tag for origin's when a copy has its name
/// and its commit, and then does not keep the name.
#[test]
fn no_copy_shows_a_tag_of_the_person_as_origins() {
    let setup = Setup::new();
    let clone = setup.clone();
    let [a, b, _] = &setup.commits;
    // origin gives up `v1` and `v2`, and branches still hold the commits
    // that the person's tags of these names have.
    setup.hold(&[
        ("heads/main", 0),
        ("tags/v1", 1),
        ("tags/v2", 2),
        ("tags/v3", 0),
    ]);
    setup.copied();
    for (tag, commit) in [("v1", b), ("v2", a), ("v3", a)] {
        git(&clone, &["tag", "--force", tag, commit]);
    }
    setup.hold(&[
        ("heads/main", 0),
        ("heads/Fix", 1),
        ("heads/fix", 1),
        ("tags/v3", 0),
    ]);
    setup.copied();
    let copies = listed(&clone, &[], &["refs/mxv/origin/tags/".to_owned()]).unwrap();
    let shown = |tag: &str, commit: &String| {
        copies.iter().any(|copy| {
            copy.name == format!("refs/mxv/origin/tags/{tag}") && copy.object == *commit
        })
    };
    assert!(!shown("v1", b), "{copies:?}");
    assert!(!shown("v2", a), "{copies:?}");
    assert!(shown("v3", a), "{copies:?}");
}

/// An earlier git, or a person, can have packed two copies that share a file.
#[test]
fn packed_copies_that_share_a_file_and_are_out_of_date_are_removed() {
    let setup = Setup::new();
    let [_, b, c] = &setup.commits;
    write(
        setup.clone().join(".git/packed-refs"),
        format!("{b} refs/mxv/origin/heads/Fix\n{c} refs/mxv/origin/heads/fix\n"),
    );
    setup.hold(&[("heads/main", 0), ("heads/Login", 0), ("heads/login", 0)]);
    setup.copied();
}

/// A killed git can leave the lock of the packed references. It stopped no
/// copy before, and it stops none of these.
#[test]
fn a_leftover_lock_of_the_packed_references_stops_no_copy() {
    let setup = Setup::new();
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1)]);
    setup.copied();
    write(setup.clone().join(".git/packed-refs.lock"), "");
    setup.hold(TWINS);
    setup.copied();
    setup.hold(&[("heads/main", 0), ("heads/Fix", 2), ("heads/fix", 0)]);
    setup.copied();
}

#[test]
fn a_commit_that_only_the_clone_holds_counts_beside_two_names_that_share_a_file() {
    let setup = Setup::new();
    let clone = setup.clone();
    setup.hold(TWINS);
    let unpushed = || unpushed_commits(&clone, &Host::mxv()).unwrap();
    git(
        &clone,
        &["checkout", "--quiet", "-b", "FIX", &setup.commits[2]],
    );
    assert_eq!(unpushed(), Vec::<String>::new());
    git(&clone, &["commit", "--quiet", "--allow-empty", "-m", "Own"]);
    let own = git(&clone, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(unpushed(), std::slice::from_ref(&own));
    // origin gives up `fix`, so its commit is only in the clone again.
    setup.hold(&[
        ("heads/main", 0),
        ("heads/Fix", 1),
        ("heads/FIX-2", 1),
        ("heads/fix-2", 1),
    ]);
    assert_eq!(unpushed(), [own, setup.commits[2].clone()]);
}

/// A person's `git gc` packs the copies, so two whose names differ only in
/// letter case can stand there until the origin has lost both.
#[test]
fn two_packed_copies_that_the_origin_lost_are_removed() {
    let setup = Setup::new();
    let [_, b, c] = &setup.commits;
    let packed = format!(
        "{b} refs/mxv/origin/heads/Fix\n{c} refs/mxv/origin/heads/fix\n{c} refs/mxv/origin/tags/V1\n{b} refs/mxv/origin/tags/v1\n"
    );
    write(setup.clone().join(".git/packed-refs"), packed);
    for held in [
        &[("heads/main", 0), ("heads/fix", 2)][..],
        &[("heads/main", 0)],
    ] {
        setup.hold(held);
        setup.copied();
    }
}

/// mxv deletes names from a mirror that the origin has lost, and can die
/// before the fetch that follows. A commit that only they held then counts as
/// unpushed again, and none that is unpushed is left out.
#[test]
fn a_mirror_that_lost_names_before_a_fetch_counts_no_commit_too_few() {
    let setup = Setup::new();
    let clone = setup.clone();
    setup.hold(TWINS);
    git(
        &clone,
        &["checkout", "--quiet", "-b", "work", &setup.commits[2]],
    );
    git(&clone, &["commit", "--quiet", "--allow-empty", "-m", "Own"]);
    let own = git(&clone, &["rev-parse", "HEAD"]).trim().to_owned();
    let unpushed = || unpushed_commits(&clone, &Host::mxv()).unwrap();
    assert_eq!(unpushed(), std::slice::from_ref(&own));
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1)]);
    assert_eq!(unpushed(), [own.clone(), setup.commits[2].clone()]);
    setup.hold(&[("heads/main", 0)]);
    let [_, b, c] = setup.commits.clone();
    assert_eq!(unpushed(), [own, c, b]);
    git(&clone, &["fsck", "--connectivity-only"]);
}

/// Counts the unpushed commits of the clone of `setup` while other commands
/// copy the same references, and returns the count with how many copies of mxv
/// another one overtook.
///
/// git runs the program below after a copy has read where the clone's
/// references are and before it moves them, so the other copy moves them first.
/// The mirror's `main` then goes to the next commit of `moves`, or the mirror
/// gets the references of the file `next`, when there is one. A copy that comes
/// after the last of `moves` is alone.
fn counted_beside_others(setup: &Setup, moves: &[usize]) -> (Result<Vec<String>, Error>, usize) {
    let root = setup.dir.path();
    let (program, log) = (root.join("beside"), root.join("log"));
    write(&log, "");
    let moves: Vec<&str> = moves
        .iter()
        .map(|commit| setup.commits[*commit].as_str())
        .collect();
    write(
        &program,
        format!(
            r#"#!/bin/sh
[ -z "$BESIDE" ] || exit 0
unset GIT_DIR
export BESIDE=1
set -- {moves}
shift "$(wc -l < '{log}')"
[ $# -gt 0 ] || exit 0
echo overtaken >> '{log}'
git -C '{clone}' fetch --quiet --no-tags --prune '{mirror}' \
  '+refs/heads/*:refs/mxv/origin/heads/*' '+refs/tags/*:refs/mxv/origin/tags/*' > /dev/null 2>&1
if [ -f '{next}' ]; then
  cp '{next}' '{mirror}/packed-refs'
else
  git --git-dir='{mirror}' update-ref refs/heads/main "$1"
fi
"#,
            next = root.join("next").display(),
            moves = moves.join(" "),
            log = log.display(),
            clone = setup.clone().display(),
            mirror = setup.mirror().display(),
        ),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let config = root.join("person.gitconfig");
    write(
        &config,
        format!("[core]\n\talternateRefsCommand = {}\n", program.display()),
    );
    let config = config.display().to_string();
    let counted = with_env(
        &[
            ("GIT_CONFIG_GLOBAL", config.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ],
        || unpushed_commits(&setup.clone(), &Host::mxv()),
    );
    let overtaken = fs::read_to_string(&log).unwrap().lines().count();
    (counted, overtaken)
}

/// Returns a setup whose clone is at the commit B and has a copy of the
/// mirror's `main` at A, while that `main` has moved on to C, which holds B.
fn behind_the_mirror() -> Setup {
    let setup = Setup::new();
    git(
        &setup.clone(),
        &["checkout", "--quiet", "--detach", &setup.commits[1]],
    );
    setup.copied();
    setup.hold(&[("heads/main", 2)]);
    setup
}

#[test]
fn a_copy_succeeds_when_another_copy_moves_the_same_reference_meanwhile() {
    let setup = behind_the_mirror();
    // The mirror stays at C.
    let (counted, overtaken) = counted_beside_others(&setup, &[2]);
    assert_eq!((counted.unwrap(), overtaken), (Vec::new(), 1));
    setup.copied();
}

#[test]
fn a_second_copy_counts_a_commit_that_the_mirror_lost_after_the_first() {
    let setup = behind_the_mirror();
    // The other copy finds B in the mirror, which then goes back to A.
    let (counted, overtaken) = counted_beside_others(&setup, &[0]);
    assert_eq!(
        (counted.unwrap(), overtaken),
        (vec![setup.commits[1].clone()], 1)
    );
    let alone = unpushed_commits(&setup.clone(), &Host::mxv()).unwrap();
    assert_eq!(alone, [setup.commits[1].clone()]);
}

#[test]
fn a_copy_that_another_copy_overtakes_twice_fails_and_counts_nothing() {
    let setup = behind_the_mirror();
    let (counted, overtaken) = counted_beside_others(&setup, &[1, 0, 2, 1]);
    let failed = counted.unwrap_err().to_string();
    assert!(failed.contains("but expected"), "{failed}");
    assert_eq!(overtaken, 2);
}

/// Copies the references while the mirror changes. It holds `during` from just
/// before git fetches from it, and `after` from just after.
fn copied_while_the_mirror_changes(
    setup: &Setup,
    during: &[(&str, usize)],
    after: &[(&str, usize)],
) {
    let root = setup.dir.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    write(root.join("during"), setup.packed(during));
    write(root.join("after"), setup.packed(after));
    write(
        bin.join("git"),
        format!(
            r#"#!/bin/sh
PATH="${{PATH#*:}}"
case " $* " in
*' fetch '*)
  cp '{root}/during' '{mirror}/packed-refs'
  git "$@"
  code=$?
  cp '{root}/after' '{mirror}/packed-refs'
  exit $code
  ;;
esac
exec git "$@"
"#,
            root = root.display(),
            mirror = setup.mirror().display(),
        ),
    );
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    with_env(
        &[
            ("PATH", path.as_str()),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ],
        || copy_mirror_refs(&setup.clone(), &Host::mxv()),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(setup.mirror().join("packed-refs")).unwrap(),
        setup.packed(after),
        "the mirror changed"
    );
    setup.assert_copied();
}

/// Returns a setup whose clone has packed copies of `main` and `feat/b`.
fn with_packed_copies() -> Setup {
    let setup = Setup::new();
    setup.hold(&[("heads/main", 0), ("heads/feat/b", 1)]);
    setup.copied();
    git(&setup.clone(), &["pack-refs", "--all"]);
    setup
}

/// The mirror's names after one more branch came, in another letter case.
const ONE_MORE: &[(&str, usize)] = &[("heads/main", 0), ("heads/Feat/a", 0), ("heads/feat/b", 2)];

#[test]
fn a_copy_reads_the_names_that_the_mirror_got_since_it_first_read_them() {
    copied_while_the_mirror_changes(&with_packed_copies(), ONE_MORE, ONE_MORE);
}

#[test]
fn a_copy_reads_the_names_that_the_mirror_had_only_while_git_copied() {
    copied_while_the_mirror_changes(
        &with_packed_copies(),
        ONE_MORE,
        &[("heads/main", 0), ("heads/feat/b", 2)],
    );
}

#[test]
fn a_second_copy_reads_the_names_that_the_mirror_got_since_the_first() {
    let setup = with_packed_copies();
    setup.hold(&[("heads/main", 2), ("heads/feat/b", 1)]);
    write(
        setup.dir.path().join("next"),
        setup.packed(&[("heads/main", 2), ("heads/Feat/a", 0), ("heads/feat/b", 2)]),
    );

    let (counted, overtaken) = counted_beside_others(&setup, &[2]);

    assert_eq!((counted.unwrap(), overtaken), (Vec::new(), 1));
    setup.assert_copied();
}
