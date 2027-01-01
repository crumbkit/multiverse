//! The tests of the count of unpushed commits against what a clone's mirror
//! holds.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests change and delete files of a repository of their own"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::error::Error;
use crate::git::archive::{local_only_commits, orphans};
use crate::git::shared_names::listed;
use crate::git::unpushed::{held_commits, unpushed_commits};
use crate::host::Host;
use crate::testing::{git, write};

/// A bare mirror that holds the commits A, B and C, and a clone of it that
/// borrows its objects and knows only A as a branch of origin.
struct Setup {
    dir: TempDir,
    commits: [String; 3],
}

impl Setup {
    fn new() -> Self {
        Self::with("files")
    }

    /// Makes both repositories with the reference format `format`.
    fn with(format: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let format = format!("--ref-format={format}");
        git(&root, &["init", "--quiet", "--initial-branch=main", "seed"]);
        let commits = ["A", "B", "C"].map(|name| {
            let seed = root.join("seed");
            git(&seed, &["commit", "--quiet", "--allow-empty", "-m", name]);
            git(&seed, &["rev-parse", "HEAD"]).trim().to_owned()
        });
        git(
            &root,
            &["clone", "--quiet", "--bare", &format, "seed", "mirror"],
        );
        let setup = Self { dir, commits };
        setup.point("refs/heads/main", 0);
        git(
            &root,
            &["clone", "--quiet", "--shared", &format, "mirror", "clone"],
        );
        setup
    }

    fn mirror(&self) -> PathBuf {
        self.dir.path().join("mirror")
    }

    fn clone(&self) -> PathBuf {
        self.dir.path().join("clone")
    }

    /// Points `reference` of the mirror at the commit with the index `commit`.
    fn point(&self, reference: &str, commit: usize) {
        let mirror = self.mirror();
        let args = ["update-ref", reference, &self.commits[commit]];
        git(&mirror, &args);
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
        let packed: String = held
            .iter()
            .map(|(name, commit)| format!("{} refs/{name}\n", self.commits[*commit]))
            .collect();
        write(self.mirror().join("packed-refs"), packed);
    }

    /// Checks out a new branch of the clone at the commit with the index
    /// `commit`.
    fn work_at(&self, commit: usize) {
        let commit = &self.commits[commit];
        git(
            &self.clone(),
            &["checkout", "--quiet", "-b", "work", commit],
        );
    }

    /// Commits to the branch of the clone, and returns the commit.
    fn commit(&self) -> String {
        let clone = self.clone();
        git(&clone, &["commit", "--quiet", "--allow-empty", "-m", "Own"]);
        git(&clone, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn unpushed(&self) -> Vec<String> {
        unpushed_commits(&self.clone(), &Host::mxv()).unwrap()
    }

    /// Returns what each reader of origin's commits answers, by its name.
    fn readers(&self) -> [(&'static str, Result<Vec<String>, Error>); 4] {
        let (clone, host) = (self.clone(), Host::mxv());
        let held = held_commits(Some(&clone), &[], &host).map(|held| {
            let commits = held.into_iter().flat_map(|held| held.commits);
            commits.map(|held| held.commit).collect()
        });
        [
            ("unpushed_commits", unpushed_commits(&clone, &host)),
            ("held_commits", held),
            ("orphans", orphans(&clone, &[], false, &host)),
            (
                "local_only_commits",
                local_only_commits(&clone, "HEAD", &host),
            ),
        ]
    }

    /// Checks that each reader fails, and that its failure holds `words`.
    fn assert_each_reader_fails(&self, words: &str) {
        for (reader, answer) in self.readers() {
            let failed = answer.expect_err(reader).to_string();
            assert!(failed.contains(words), "{reader}: {failed}");
        }
    }
}

const TWINS: &[(&str, usize)] = &[("heads/main", 0), ("heads/Fix", 1), ("heads/fix", 2)];

/// A name of the mirror that shares a file with another one holds no commit for
/// the count. The clone's own remote branches hold theirs.
#[test]
fn a_commit_that_only_names_that_share_a_file_hold_counts_as_unpushed() {
    let setup = Setup::new();
    let [_, b, c] = setup.commits.clone();
    setup.work_at(2);
    for names in [
        ["Fix", "fix"],
        ["Fix", "fix/a"],
        ["Feat/a", "feat/b"],
        ["strasse/a", "stra\u{df}e/b"],
        ["\u{3b1}\u{3c3}", "\u{3b1}\u{3c2}"],
        ["cafe\u{301}/a", "caf\u{e9}/b"],
    ] {
        let [first, second] = names.map(|name| format!("heads/{name}"));
        setup.hold(&[("heads/main", 0), (&second, 2)]);
        assert_eq!(setup.unpushed(), Vec::<String>::new(), "{names:?}");
        setup.hold(&[("heads/main", 0), (&first, 1), (&second, 2)]);
        for (reader, answer) in setup.readers() {
            let expected = if reader == "orphans" {
                Vec::new()
            } else {
                vec![c.clone(), b.clone()]
            };
            assert_eq!(answer.expect(reader), expected, "{reader} {names:?}");
        }
        setup.hold(&[("heads/main", 0), (&first, 1), (&second, 2), ("tags/v1", 2)]);
        assert_eq!(setup.unpushed(), Vec::<String>::new(), "{names:?}");
    }
    setup.hold(TWINS);
    let branch = "refs/remotes/origin/fix";
    git(&setup.clone(), &["update-ref", branch, &c]);
    assert_eq!(setup.unpushed(), Vec::<String>::new());
    let own = setup.commit();
    assert_eq!(setup.unpushed(), [own]);
}

/// mxv deletes names from a mirror that the origin has lost, and can die
/// before the fetch that follows.
#[test]
fn a_mirror_that_lost_names_before_a_fetch_counts_no_commit_too_few() {
    let setup = Setup::new();
    let [_, b, c] = setup.commits.clone();
    setup.work_at(2);
    let own = setup.commit();
    setup.hold(TWINS);
    assert_eq!(setup.unpushed(), [own.clone(), c.clone(), b.clone()]);
    setup.hold(&[("heads/main", 0), ("heads/Fix", 1)]);
    assert_eq!(setup.unpushed(), [own.clone(), c.clone()]);
    setup.hold(&[("heads/main", 0)]);
    assert_eq!(setup.unpushed(), [own, c, b]);
}

#[test]
fn a_count_changes_no_reference_of_the_clone() {
    for format in ["files", "reftable"] {
        let setup = Setup::with(format);
        setup.point("refs/heads/feature", 2);
        setup.work_at(2);
        let references = || listed(&setup.clone(), &[], &["refs/".to_owned()]).unwrap();
        let before = references();
        for (reader, answer) in setup.readers() {
            assert_eq!(answer.expect(reader), Vec::<String>::new(), "{reader}");
        }
        assert_eq!(references(), before, "{format}");
    }
}

/// An mxv before 0.33.0 wrote copies of the mirror's heads and tags into the
/// clone, and another command can write one at any time.
#[test]
fn a_copy_in_the_clone_holds_no_commit_that_the_mirror_does_not_hold() {
    let setup = Setup::new();
    let [_, b, c] = setup.commits.clone();
    setup.work_at(2);
    for copy in ["heads/work", "tags/v1"] {
        let copy = format!("refs/mxv/origin/{copy}");
        git(&setup.clone(), &["update-ref", &copy, &c]);
    }
    for (reader, answer) in setup.readers() {
        // An archive names only the newest commit of a line, and keeps what
        // `HEAD` holds without it.
        let expected = if reader == "orphans" {
            Vec::new()
        } else {
            vec![c.clone(), b.clone()]
        };
        assert_eq!(answer.expect(reader), expected, "{reader}");
    }
}

/// An mxv before 0.3.0 kept copies of origin's notes, which the mirror does
/// not hold.
#[test]
fn an_earlier_copy_of_origins_notes_still_holds_them() {
    let setup = Setup::new();
    let clone = setup.clone();
    git(&clone, &["notes", "add", "-m", "Reviewed"]);
    let note = git(&clone, &["rev-parse", "refs/notes/commits"]);
    assert_eq!(setup.unpushed(), [note.trim().to_owned()]);
    let copy = "refs/mxv/origin/notes/commits";
    git(&clone, &["update-ref", copy, note.trim()]);
    assert_eq!(setup.unpushed(), Vec::<String>::new());
}

#[test]
fn a_tag_with_a_message_holds_the_commit_that_it_names() {
    let setup = Setup::new();
    setup.work_at(2);
    let args = ["tag", "-a", "-m", "One", "v1", &setup.commits[2]];
    git(&setup.mirror(), &args);
    assert_eq!(setup.unpushed(), Vec::<String>::new());
}

#[test]
fn a_mirror_with_thousands_of_names_is_counted() {
    let setup = Setup::new();
    setup.work_at(2);
    let names: Vec<String> = (0..9000).map(|one| format!("tags/v{one}")).collect();
    let mut held: Vec<(&str, usize)> = names.iter().map(|name| (name.as_str(), 1)).collect();
    held.push(("heads/main", 0));
    setup.hold(&held);
    assert_eq!(setup.unpushed(), [setup.commits[2].clone()]);
}

#[test]
fn a_mirror_without_names_holds_no_commit() {
    for format in ["files", "reftable"] {
        let setup = Setup::with(format);
        setup.work_at(2);
        setup.point("refs/heads/feature", 2);
        assert_eq!(setup.unpushed(), Vec::<String>::new(), "{format}");
        for name in ["refs/heads/main", "refs/heads/feature"] {
            git(&setup.mirror(), &["update-ref", "-d", name]);
        }
        let [_, b, c] = setup.commits.clone();
        assert_eq!(setup.unpushed(), [c, b], "{format}");
    }
}

#[test]
fn a_name_of_the_mirror_whose_commit_is_missing_stops_each_reader() {
    let setup = Setup::new();
    setup.work_at(2);
    let missing = "1".repeat(40);
    write(
        setup.mirror().join("packed-refs"),
        format!(
            "{} refs/heads/main\n{missing} refs/heads/gone\n",
            setup.commits[2]
        ),
    );
    setup.assert_each_reader_fails(&missing);
}

/// Changes the mode of `path` to `mode` while `check` runs.
fn with_mode(path: &Path, mode: u32, check: impl FnOnce()) {
    let before = fs::metadata(path).unwrap().permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    check();
    fs::set_permissions(path, before).unwrap();
}

#[test]
fn a_mirror_that_cannot_be_read_stops_each_reader() {
    let setup = Setup::new();
    let mirror = setup.mirror();
    setup.work_at(2);
    setup.hold(&[("heads/main", 2)]);
    with_mode(&mirror.join("packed-refs"), 0, || {
        setup.assert_each_reader_fails("packed-refs");
    });
    setup.hold(&[]);
    setup.point("refs/heads/main", 2);
    for unread in ["refs/heads", "refs/heads/main"] {
        with_mode(&mirror.join(unread), 0, || {
            setup.assert_each_reader_fails(unread);
        });
    }
    write(mirror.join("refs/heads/bad"), "junk\n");
    setup.assert_each_reader_fails("refs/heads/bad");
    fs::rename(&mirror, setup.dir.path().join("elsewhere")).unwrap();
    setup.assert_each_reader_fails("mirror");
}

/// The mirror also holds the branch in its one file of packed names, so git
/// lists it with that commit.
#[test]
fn a_mirror_with_a_folder_of_names_that_cannot_be_read_stops_each_reader() {
    let setup = Setup::new();
    let mirror = setup.mirror();
    setup.work_at(2);
    setup.hold(&[("heads/main", 0), ("heads/feat/x", 2), ("tags/v/1", 0)]);
    setup.point("refs/heads/feat/x", 0);
    setup.point("refs/tags/v/1", 1);
    for unread in [
        "refs",
        "refs/heads",
        "refs/heads/feat",
        "refs/tags",
        "refs/tags/v",
    ] {
        for mode in [0, 0o311, 0o444] {
            with_mode(&mirror.join(unread), mode, || {
                setup.assert_each_reader_fails("mirror");
            });
        }
    }
    let [_, b, c] = setup.commits.clone();
    assert_eq!(setup.unpushed(), [c]);
    setup.point("refs/tags/v/1", 0);
    assert_eq!(setup.unpushed(), [setup.commits[2].clone(), b]);
}

/// The mirror also holds the branch in its one file of packed names, so git
/// lists it with that commit.
#[test]
fn a_mirror_with_an_entry_that_is_no_folder_and_no_file_stops_each_reader() {
    let setup = Setup::new();
    let heads = setup.mirror().join("refs/heads");
    let nowhere = setup.dir.path().join("nowhere");
    setup.work_at(2);
    setup.hold(&[("heads/main", 0), ("heads/feat/x", 2)]);
    let feat = heads.join("feat");
    symlink(&nowhere, &feat).unwrap();
    setup.assert_each_reader_fails("refs/heads/feat");
    fs::remove_file(&feat).unwrap();

    fs::create_dir(&feat).unwrap();
    let branch = feat.join("x");
    symlink(&nowhere, &branch).unwrap();
    setup.assert_each_reader_fails("refs/heads/feat/x");
    fs::remove_file(&branch).unwrap();

    let _listener = UnixListener::bind(heads.join("s")).unwrap();
    setup.assert_each_reader_fails("refs/heads/s");
    fs::remove_file(heads.join("s")).unwrap();

    // A command that changes the branch holds such a file meanwhile.
    write(feat.join("x.lock"), "");
    assert_eq!(setup.unpushed(), Vec::<String>::new());
}

#[test]
fn a_mirror_whose_tables_cannot_be_read_stops_each_reader() {
    let setup = Setup::with("reftable");
    setup.work_at(2);
    setup.point("refs/heads/feature", 2);
    let tables = setup.mirror().join("reftable");
    with_mode(&tables, 0, || setup.assert_each_reader_fails("reftable"));
    let list = tables.join("tables.list");
    fs::rename(&list, tables.join("aside")).unwrap();
    setup.assert_each_reader_fails("tables.list");
}

#[test]
fn a_clone_that_cannot_say_which_mirror_it_shares_stops_each_reader() {
    let setup = Setup::new();
    setup.work_at(0);
    let alternates = setup.clone().join(".git/objects/info/alternates");
    with_mode(&alternates, 0, || {
        setup.assert_each_reader_fails("alternates");
    });
}

/// A clone that shares no mirror is counted against the branches of origin
/// that it last fetched, and against copies that an earlier mxv left.
#[test]
fn a_clone_without_a_mirror_is_counted_against_what_it_holds_itself() {
    let setup = Setup::new();
    let clone = setup.clone();
    let [_, b, c] = setup.commits.clone();
    setup.work_at(2);
    git(&clone, &["repack", "--quiet", "-a", "-d"]);
    fs::remove_file(clone.join(".git/objects/info/alternates")).unwrap();
    assert_eq!(setup.unpushed(), [c.clone(), b.clone()]);
    git(&clone, &["update-ref", "refs/mxv/origin/heads/feature", &b]);
    assert_eq!(setup.unpushed(), std::slice::from_ref(&c));
    git(&clone, &["update-ref", "refs/remotes/origin/feature", &c]);
    assert_eq!(setup.unpushed(), Vec::<String>::new());
}
