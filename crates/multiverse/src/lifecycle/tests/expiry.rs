//! Which archives expire, and that the deletion of an expired one checks
//! everything again.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use super::*;
use crate::archive::{Held, held};
use crate::backend::{Backend as _, KnowsOrigin, RefHolder};
use crate::git::with_env;
use crate::testing::{advance_origin, by_person};

/// Returns a setup whose workspaces are clones of a mirror.
fn clones() -> Setup {
    let mut setup = fresh();
    setup.workspaces = setup.workspaces.with_mirrors(setup.base.join("mirrors"));
    setup
}

/// Commits a file `file` in `checkout`, and returns the commit.
fn commit(checkout: &Path, file: &str) -> String {
    write(checkout.join(file), "text\n");
    git(checkout, &["add", file]);
    git(checkout, &["commit", "--quiet", "-m", file]);
    head(checkout)
}

fn head(checkout: &Path) -> String {
    git(checkout, &["rev-parse", "HEAD"]).trim().to_owned()
}

impl Setup {
    /// Makes the workspace with a commit that origin's `main` holds, and
    /// returns its checkout.
    fn merged(&self) -> PathBuf {
        let checkout = self.create().checkouts[0].path.clone();
        commit(&checkout, "change.txt");
        git(
            &checkout,
            &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
        );
        git(&checkout, &["fetch", "--quiet", "origin"]);
        checkout
    }

    /// Fetches origin into the mirror of `archive`, as the next `mxv new` of
    /// the repository does.
    fn mirror_moves_on(&self, archive: &Archive) {
        self.fetch_into(archive.checkouts[0].mirror.as_deref().unwrap());
    }

    /// Fetches origin into the mirror of the live workspace.
    fn mirror_moves_on_before(&self) {
        let workspace = self.workspaces.store.read(&name()).unwrap().unwrap();
        self.fetch_into(workspace.checkouts[0].mirror().unwrap());
    }

    fn fetch_into(&self, mirror: &Path) {
        let url = self
            .workspaces
            .backend
            .origin_url(&self.fixture.clone)
            .unwrap();
        self.workspaces
            .backend
            .fetch_mirror(mirror, &by_person(&url), "main")
            .unwrap();
    }

    /// Archives the workspace, after which the mirror fetches origin.
    fn put_away(&self) -> Archive {
        let archive = self.archive();
        self.mirror_moves_on(&archive);
        archive
    }

    fn unexpired(&self, archive: &Archive) -> Option<Unexpired> {
        let lifecycle = self.lifecycle();
        let records = lifecycle.expiry_records().unwrap();
        lifecycle.unexpired(&records, archive).unwrap()
    }

    /// Checks that `archive` holds exactly `held`, and that neither the
    /// check nor the deletion of an expired archive deletes it.
    fn assert_held(&self, archive: &Archive, held: &[Held]) {
        assert_eq!(
            self.unexpired(archive),
            Some(Unexpired::Holds(held.to_vec()))
        );
        let ended = self
            .lifecycle()
            .expire_archive(archive, &VolumesAsked::default())
            .unwrap();
        assert!(
            matches!(&ended, Expired::Kept(Unexpired::Holds(found)) if found == held),
            "{ended:?}"
        );
        assert_eq!(self.archive_record().as_ref(), Some(archive));
    }

    /// Expires `archive` and checks that all of it is gone.
    fn assert_expires(&self, archive: &Archive) {
        assert_eq!(self.unexpired(archive), None);
        let ended = self
            .lifecycle()
            .expire_archive(archive, &VolumesAsked::default())
            .unwrap();
        assert!(
            matches!(ended, Expired::Ended(ArchiveDeleted::Done(_))),
            "{ended:?}"
        );
        assert_eq!(self.archive_record(), None);
        assert!(!self.archives.data_of(&archive.id).exists());
        assert_eq!(self.mirror_pins(archive), "");
    }

    /// Returns the pins that the repository of `archive` holds for it.
    fn mirror_pins(&self, archive: &Archive) -> String {
        let checkout = &archive.checkouts[0];
        let dir = format!("--git-dir={}", checkout.pin_repository().display());
        let dir = if checkout.mirror.is_some() {
            dir
        } else {
            format!("{dir}/.git")
        };
        git(
            &self.base,
            &[
                &dir,
                "for-each-ref",
                "--format=%(refname)",
                checkout.pin_dir(),
            ],
        )
    }

    /// Makes `held` the branches and tags of the mirror of `archive`, each with
    /// its object, and returns the mirror. They stand in one file, where names
    /// that differ only in letter case stay apart on every file system.
    fn mirror_holds(&self, archive: &Archive, held: &[(&str, &str)]) -> PathBuf {
        let mirror = archive.checkouts[0].mirror.clone().unwrap();
        let dir = format!("--git-dir={}", mirror.display());
        let listed = "--format=%(objectname) %(refname)";
        let mut packed = git(&self.base, &[&dir, "for-each-ref", listed, "refs/mxv"]);
        for (name, object) in held {
            packed.push_str(&format!("{object} refs/{name}\n"));
        }
        for kind in ["heads", "tags"] {
            let names = mirror.join("refs").join(kind);
            fs::remove_dir_all(&names).unwrap();
            fs::create_dir(&names).unwrap();
        }
        write(mirror.join("packed-refs"), packed);
        mirror
    }

    /// Writes `archive`'s record again after `change`.
    fn rewrite(&self, archive: &Archive, change: impl FnOnce(&mut Archive)) -> Archive {
        let mut changed = archive.clone();
        change(&mut changed);
        write(
            self.archives.dir_of(&archive.name).join("archive.json"),
            serde_json::to_string(&changed).unwrap(),
        );
        changed
    }
}

#[test]
fn a_merged_archive_whose_old_default_branch_origin_holds_expires() {
    let setup = clones();
    let checkout = setup.merged();
    write(checkout.join(".git/info/exclude"), ".env\n");
    write(checkout.join(".env"), "SECRET=1\n");
    // Another workspace of the repository made the mirror fetch the merge, so
    // the old commit of the clone's main is no branch of origin any more.
    setup.mirror_moves_on_before();

    let archive = setup.put_away();

    let kept = &archive.checkouts[0].kept;
    assert!(
        kept.branches.contains_key("main"),
        "the archive keeps the main that the clone started with: {kept:?}"
    );
    assert!(setup.archives.ignored_tar(&archive).is_some());
    assert!(!setup.mirror_pins(&archive).is_empty());
    setup.assert_expires(&archive);
}

#[test]
fn a_merged_archive_stays_until_the_mirror_has_fetched_the_merge() {
    let setup = clones();
    setup.merged();
    let archive = setup.archive();
    assert_eq!(archive.checkouts[0].local_only, [] as [String; 0]);
    setup.assert_held(&archive, &[Held::PushedCommits(1)]);

    setup.mirror_moves_on(&archive);

    setup.assert_expires(&archive);
}

#[test]
fn an_archive_of_a_worktree_expires_when_its_repositorys_copy_of_origin_holds_the_commit() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    setup.assert_expires(&archive);

    let setup = fresh();
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "change.txt");
    let archive = setup.archive();
    // The branch of the workspace and a local tag stay in the repository, and
    // neither says that origin holds the commit.
    git(
        &setup.fixture.clone,
        &["tag", "mine", &archive.checkouts[0].commit],
    );
    setup.assert_held(&archive, &[Held::Commits(1)]);
}

#[test]
fn commits_that_origin_lacked_on_the_day_of_the_archive_keep_it() {
    let setup = clones();
    let checkout = setup.merged();
    commit(&checkout, "one.txt");
    commit(&checkout, "two.txt");
    let archive = setup.put_away();
    assert_eq!(archive.checkouts[0].local_only.len(), 2);

    setup.assert_held(&archive, &[Held::Commits(2)]);

    // Somebody pushed the last commit later. The record still says that the
    // commits were local, so the archive stays.
    let mirror = archive.checkouts[0].pin_repository().display().to_string();
    let origin = setup.fixture.origin.display().to_string();
    let to = format!("{}:refs/heads/later", archive.checkouts[0].pin);
    git(
        &setup.base,
        &[
            &format!("--git-dir={mirror}"),
            "push",
            "--quiet",
            &origin,
            &to,
        ],
    );
    setup.mirror_moves_on(&archive);
    setup.assert_held(&archive, &[Held::Commits(2)]);
}

#[test]
fn a_local_commit_above_a_pushed_one_is_counted_apart_until_the_mirror_fetches() {
    let setup = clones();
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "pushed.txt");
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    commit(&checkout, "local.txt");
    let archive = setup.archive();
    assert_eq!(archive.checkouts[0].local_only.len(), 1);
    setup.assert_held(&archive, &[Held::Commits(1), Held::PushedCommits(1)]);

    setup.mirror_moves_on(&archive);

    setup.assert_held(&archive, &[Held::Commits(1)]);
}

/// A mirror that loses a branch between two counts: each count gives the next
/// of these numbers.
struct Shrinking(RefCell<Vec<usize>>);

impl KnowsOrigin for Shrinking {
    fn unheld(&self, _: RefHolder<'_>, objects: &[String]) -> Result<Vec<String>, Error> {
        Ok(objects.to_vec())
    }

    fn count_unheld(&self, _: RefHolder<'_>, _: &[String]) -> Result<usize, Error> {
        Ok(self.0.borrow_mut().remove(0))
    }
}

#[test]
fn a_local_commit_stays_local_when_the_mirror_loses_a_branch_between_the_counts() {
    let setup = clones();
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "local.txt");
    let archive = setup.archive();
    assert_eq!(archive.checkouts[0].local_only.len(), 1);

    for (counts, expected) in [
        ([1, 5], vec![Held::Commits(1)]),
        ([3, 5], vec![Held::Commits(1), Held::PushedCommits(2)]),
    ] {
        let mirror = Shrinking(RefCell::new(counts.to_vec()));
        assert_eq!(held(&mirror, &archive).unwrap(), expected, "{counts:?}");
    }
}

#[test]
fn a_branch_that_origin_deleted_without_a_merge_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "change.txt");
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    git(&checkout, &["fetch", "--quiet", "origin"]);
    let archive = setup.put_away();
    assert_eq!(archive.checkouts[0].local_only, [] as [String; 0]);
    assert_eq!(setup.unexpired(&archive), None);

    git(&setup.fixture.origin, &["branch", "-D", "triage"]);
    setup.mirror_moves_on(&archive);

    setup.assert_held(&archive, &[Held::PushedCommits(1)]);
}

#[test]
fn uncommitted_work_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    write(checkout.join("change.txt"), "edited\n");
    let archive = setup.put_away();

    setup.assert_held(&archive, &[Held::UncommittedWork]);
}

#[test]
fn a_stash_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    write(checkout.join("change.txt"), "edited\n");
    git(&checkout, &["stash", "--quiet"]);
    let archive = setup.put_away();

    setup.assert_held(&archive, &[Held::Stashes(1)]);
}

#[test]
fn a_side_branch_that_origin_lacks_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["switch", "--quiet", "-c", "side"]);
    commit(&checkout, "side.txt");
    git(&checkout, &["switch", "--quiet", "triage"]);
    setup.mirror_moves_on_before();
    let archive = setup.put_away();
    assert_eq!(archive.checkouts[0].kept.branches.len(), 2);

    setup.assert_held(&archive, &[Held::Branches(1)]);
}

#[test]
fn a_local_tag_keeps_the_archive_unless_it_only_names_a_commit_of_origin() {
    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["tag", "light"]);
    let archive = setup.put_away();
    assert_eq!(archive.checkouts[0].kept.tags.len(), 1);
    assert_eq!(setup.unexpired(&archive), None);

    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["tag", "-a", "noted", "-m", "What I learned"]);
    write(checkout.join("change.txt"), "a tagged file\n");
    let file = git(&checkout, &["hash-object", "-w", "change.txt"]);
    git(&checkout, &["tag", "file", file.trim()]);
    git(&checkout, &["checkout", "--quiet", "--", "change.txt"]);
    git(&checkout, &["switch", "--quiet", "--detach"]);
    commit(&checkout, "tagged.txt");
    git(&checkout, &["tag", "far"]);
    git(&checkout, &["switch", "--quiet", "triage"]);
    let archive = setup.put_away();

    setup.assert_held(&archive, &[Held::Tags(3)]);
}

#[test]
fn an_annotated_tag_that_somebody_pushed_after_the_archive_does_not_keep_it() {
    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["tag", "-a", "noted", "-m", "What I learned"]);
    let archive = setup.put_away();
    setup.assert_held(&archive, &[Held::Tags(1)]);
    let mirror = format!(
        "--git-dir={}",
        archive.checkouts[0].pin_repository().display()
    );
    let pin = format!("{}/tags/noted", archive.checkouts[0].pin_dir());
    let origin = setup.fixture.origin.display().to_string();
    git(
        &setup.base,
        &[
            &mirror,
            "push",
            "--quiet",
            &origin,
            &format!("{pin}:refs/tags/noted"),
        ],
    );
    setup.mirror_moves_on(&archive);

    setup.assert_expires(&archive);
}

#[test]
fn a_reference_of_a_worktree_keeps_the_archive() {
    for make in [clones, fresh] {
        let setup = make();
        let checkout = setup.create().checkouts[0].path.clone();
        git(&checkout, &["switch", "--quiet", "--detach"]);
        let own = commit(&checkout, "mine.txt");
        git(&checkout, &["update-ref", "refs/worktree/mine", &own]);
        git(&checkout, &["switch", "--quiet", "triage"]);
        let archive = setup.archive();

        setup.assert_held(&archive, &[Held::WorktreeReferences(1)]);
    }
}

#[test]
fn a_commit_that_only_a_backup_reference_holds_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["switch", "--quiet", "--detach"]);
    let own = commit(&checkout, "mine.txt");
    git(&checkout, &["update-ref", "refs/backup/mine", &own]);
    git(&checkout, &["switch", "--quiet", "triage"]);
    let archive = setup.put_away();
    assert_eq!(archive.checkouts[0].kept.orphans, [own]);

    setup.assert_held(&archive, &[Held::Commits(1)]);
}

#[test]
fn files_beside_the_checkouts_and_a_workspace_manifest_keep_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    write(
        checkout.parent().unwrap().join("notes.md"),
        "what I found\n",
    );
    let archive = setup.put_away();
    setup.assert_held(&archive, &[Held::LooseFiles]);

    let setup = clones();
    let checkout = setup.merged();
    write(
        checkout.parent().unwrap().join("mxv.toml"),
        "disposable = []\n",
    );
    let archive = setup.put_away();
    setup.assert_held(&archive, &[Held::WorkspaceManifest]);
}

#[test]
fn every_thing_that_an_archive_holds_is_named() {
    let setup = clones();
    let checkout = setup.merged();
    write(
        checkout.parent().unwrap().join("notes.md"),
        "what I found\n",
    );
    write(checkout.join("change.txt"), "stashed\n");
    git(&checkout, &["stash", "--quiet"]);
    commit(&checkout, "local.txt");
    write(checkout.join("change.txt"), "edited\n");
    let archive = setup.put_away();

    setup.assert_held(
        &archive,
        &[
            Held::Commits(1),
            Held::UncommittedWork,
            Held::Stashes(1),
            Held::LooseFiles,
        ],
    );
}

#[test]
fn an_archive_whose_mirror_is_gone_or_whose_commit_is_strange_stays() {
    let setup = clones();
    setup.merged();
    let archive = setup.put_away();
    let mirror = archive.checkouts[0].mirror.clone().unwrap();
    let strange = ["main", "--all", &"0".repeat(40), "ABCDEF"];
    for commit in strange {
        let odd = setup.rewrite(&archive, |record| {
            commit.clone_into(&mut record.checkouts[0].commit);
        });
        let ended = setup
            .lifecycle()
            .expire_archive(&odd, &VolumesAsked::default());
        assert!(ended.is_err(), "{commit}: {ended:?}");
        assert_eq!(setup.archive_record(), Some(odd), "{commit}");
    }
    let archive = setup.rewrite(&archive, |_| {});
    fs::rename(&mirror, setup.base.join("elsewhere.git")).unwrap();

    let ended = setup
        .lifecycle()
        .expire_archive(&archive, &VolumesAsked::default());

    assert!(
        matches!(ended, Err(Error::CommandFailed { .. })),
        "{ended:?}"
    );
    assert_eq!(setup.archive_record(), Some(archive));
}

#[test]
fn a_mirror_without_any_branch_holds_nothing_for_origin() {
    let setup = clones();
    setup.merged();
    setup.mirror_moves_on_before();
    let archive = setup.put_away();
    let mirror = archive.checkouts[0].mirror.clone().unwrap();
    let dir = format!("--git-dir={}", mirror.display());
    for name in git(
        &setup.base,
        &[&dir, "for-each-ref", "--format=%(refname)", "refs/heads"],
    )
    .lines()
    {
        git(&setup.base, &[&dir, "update-ref", "-d", name]);
    }

    let held = setup.unexpired(&archive);

    assert!(
        matches!(&held, Some(Unexpired::Holds(held)) if matches!(held[..], [Held::PushedCommits(2), Held::Branches(1)])),
        "{held:?}"
    );
}

/// A name of the mirror that shares a file with another one holds no commit for
/// the expiry, as for the count of a removal.
#[test]
fn a_commit_that_only_names_that_share_a_file_hold_keeps_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    let base = git(&checkout, &["rev-parse", "HEAD^"]).trim().to_owned();
    let archive = setup.put_away();
    let commit = archive.checkouts[0].commit.clone();
    let main = ("heads/main", base.as_str());
    for names in [["Fix", "fix"], ["Fix", "fix/a"], ["Feat/a", "feat/b"]] {
        let [first, second] = names.map(|name| format!("heads/{name}"));
        setup.mirror_holds(&archive, &[main, (&second, &commit)]);
        assert_eq!(setup.unexpired(&archive), None, "{names:?}");

        setup.mirror_holds(&archive, &[main, (&first, &base), (&second, &commit)]);

        setup.assert_held(&archive, &[Held::PushedCommits(1)]);
    }
    let twins = [("heads/Fix", base.as_str()), ("heads/fix", &base)];
    setup.mirror_holds(&archive, &[("heads/main", &commit), twins[0], twins[1]]);

    setup.assert_expires(&archive);
}

#[test]
fn an_annotated_tag_is_held_by_a_tag_of_origin_that_shares_no_file() {
    let setup = clones();
    let checkout = setup.merged();
    git(&checkout, &["tag", "-a", "noted", "-m", "What I learned"]);
    let tag = git(&checkout, &["rev-parse", "refs/tags/noted"]);
    let tag = tag.trim();
    let archive = setup.put_away();
    let commit = archive.checkouts[0].commit.clone();
    let main = ("heads/main", commit.as_str());
    for held in [
        &[main][..],
        &[main, ("heads/noted", tag)],
        &[main, ("tags/V1", &commit), ("tags/v1", tag)],
    ] {
        setup.mirror_holds(&archive, held);
        setup.assert_held(&archive, &[Held::Tags(1)]);
    }
    setup.mirror_holds(&archive, &[main, ("tags/v1", tag)]);

    setup.assert_expires(&archive);
}

/// The mirror also holds the branch in its one file of packed names, so git
/// lists it with that commit.
#[test]
fn an_archive_stays_while_a_folder_of_the_mirrors_names_cannot_be_read() {
    let setup = clones();
    let checkout = setup.merged();
    let base = git(&checkout, &["rev-parse", "HEAD^"]).trim().to_owned();
    let archive = setup.put_away();
    let commit = archive.checkouts[0].commit.clone();
    let held = [("heads/main", base.as_str()), ("heads/feat/x", &commit)];
    let mirror = setup.mirror_holds(&archive, &held);
    let dir = format!("--git-dir={}", mirror.display());
    let branch = "refs/heads/feat/x";
    git(&setup.base, &[&dir, "update-ref", branch, &base]);
    for unread in ["refs/heads", "refs/heads/feat", "refs/tags"] {
        let folder = mirror.join(unread);
        let before = fs::metadata(&folder).unwrap().permissions();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o0)).unwrap();

        let ended = setup
            .lifecycle()
            .expire_archive(&archive, &VolumesAsked::default());

        fs::set_permissions(&folder, before).unwrap();
        assert!(ended.is_err(), "{unread}: {ended:?}");
        assert_eq!(setup.archive_record().as_ref(), Some(&archive), "{unread}");
    }
    setup.assert_held(&archive, &[Held::PushedCommits(1)]);
    git(&setup.base, &[&dir, "update-ref", branch, &commit]);

    setup.assert_expires(&archive);
}

/// Leaves the archive of a worktree whose commit origin held on the day of
/// the archive and lost later, and returns the archive and a commit of
/// origin's `main`.
fn lost_by_origin(setup: &Setup) -> (Archive, String) {
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "change.txt");
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    let archive = setup.archive();
    assert_eq!(archive.checkouts[0].local_only, [] as [String; 0]);
    git(&setup.fixture.origin, &["branch", "-D", "triage"]);
    let main = advance_origin(&setup.fixture);
    (archive, main)
}

#[test]
fn a_replaced_commit_joins_no_archive_to_origin() {
    let setup = fresh();
    let clone = &setup.fixture.clone;
    let (archive, main) = lost_by_origin(&setup);
    git(clone, &["fetch", "--quiet", "--prune", "origin"]);
    // The person's repository shows the archived commit as the parent of a
    // commit of origin, which it is not.
    git(
        clone,
        &["replace", "--graft", &main, &archive.checkouts[0].commit],
    );

    setup.assert_held(&archive, &[Held::Commits(1)]);
}

#[test]
fn a_graft_joins_no_archive_to_origin() {
    let setup = fresh();
    let clone = &setup.fixture.clone;
    let (archive, main) = lost_by_origin(&setup);
    git(clone, &["fetch", "--quiet", "--prune", "origin"]);
    let graft = format!("{main} {}\n", archive.checkouts[0].commit);
    let file = clone.join(".git/info/grafts");
    write(&file, &graft);
    setup.assert_held(&archive, &[Held::Commits(1)]);

    // The caller's variable names such a file too.
    let elsewhere = setup.base.join("grafts");
    fs::rename(&file, &elsewhere).unwrap();
    let elsewhere = elsewhere.display().to_string();
    with_env(&[("GIT_GRAFT_FILE", &elsewhere)], || {
        setup.assert_held(&archive, &[Held::Commits(1)]);
    });
}

#[test]
fn a_repository_that_the_callers_variables_name_answers_for_no_archive() {
    let setup = fresh();
    let clone = &setup.fixture.clone;
    let (archive, _) = lost_by_origin(&setup);
    // Another clone still shows the branch that origin lost.
    let other = setup.base.join("other");
    git(
        &setup.base,
        &[
            "clone",
            "--quiet",
            "--mirror",
            &clone.display().to_string(),
            "other",
        ],
    );
    git(clone, &["fetch", "--quiet", "--prune", "origin"]);
    let other = other.display().to_string();

    for variable in ["GIT_DIR", "GIT_COMMON_DIR"] {
        with_env(&[(variable, &other)], || {
            assert_eq!(
                setup.unexpired(&archive),
                Some(Unexpired::Holds(vec![Held::Commits(1)])),
                "{variable}"
            );
        });
    }
}

#[test]
fn an_archive_with_the_mark_of_a_stopped_restore_is_left_to_a_repair() {
    let setup = clones();
    setup.merged();
    let archive = setup.put_away();
    let planned = setup
        .workspaces
        .plan_restore(&setup.archives, &name(), RestoreOptions::default())
        .unwrap();
    let RestorePlanned::Ready(plan) = planned else {
        panic!("{planned:?}");
    };
    // A kill runs no undo, so the mark and what the restore made stay.
    set_hook(|step| {
        assert_ne!(step, "directory", "killed by the test");
        Ok(())
    });
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        setup
            .workspaces
            .restore(&setup.archives, *plan, &setup.runs)
            .map(drop)
    }));
    HOOK.with(|hook| *hook.borrow_mut() = None);
    assert!(killed.is_err());
    let marked = setup.archive_record().unwrap();
    assert!(marked.restoring.is_some());

    // The question was about the archive before the restore began.
    let ended = setup
        .lifecycle()
        .expire_archive(&archive, &VolumesAsked::default())
        .unwrap();
    assert!(
        matches!(ended, Expired::Ended(ArchiveDeleted::Changed)),
        "{ended:?}"
    );
    setup.assert_held(&marked, &[Held::StoppedRestore]);
}

#[test]
fn an_archive_that_was_restored_and_archived_again_during_the_question_stays() {
    let setup = fresh();
    let (first, second) = archived_twice(&setup);

    let ended = setup
        .lifecycle()
        .expire_archive(&first, &VolumesAsked::default())
        .unwrap();

    assert!(
        matches!(ended, Expired::Ended(ArchiveDeleted::Changed)),
        "{ended:?}"
    );
    assert_eq!(setup.archive_record(), Some(second));
}

#[test]
fn neither_half_of_a_move_that_stopped_expires() {
    let setup = fresh();
    let earlier = setup.reused();
    setup.stop_the_move("renamed");
    let records = setup.lifecycle().expiry_records().unwrap();
    let halves: Vec<Archive> = records
        .archives
        .archives
        .iter()
        .filter(|archive| archive.id == earlier.id)
        .cloned()
        .collect();
    assert_eq!(halves.len(), 2);
    for (half, other) in [(&halves[0], &halves[1]), (&halves[1], &halves[0])] {
        let ended = setup
            .lifecycle()
            .expire_archive(half, &VolumesAsked::default())
            .unwrap();

        assert!(
            matches!(&ended, Expired::Kept(Unexpired::HalfMoved(name)) if *name == other.name),
            "{ended:?}"
        );
        assert_eq!(
            setup.archives.read(&half.name).unwrap().as_ref(),
            Some(half)
        );
    }
}

#[test]
fn an_archive_stays_while_the_record_that_could_be_its_other_half_cannot_be_read() {
    let setup = fresh();
    let earlier = setup.reused();
    let tar = setup.archives.ignored_tar(&earlier).unwrap();
    setup.stop_the_move("renamed");
    let dated = setup
        .archives
        .list()
        .unwrap()
        .archives
        .into_iter()
        .find(|archive| archive.name != name())
        .unwrap();
    for (unreadable, whole) in [(name(), &dated), (dated.name.clone(), &earlier)] {
        let path = setup.archives.dir_of(&unreadable).join("archive.json");
        let record = fs::read_to_string(&path).unwrap();
        write(&path, "{ damaged");

        let deleted = setup
            .lifecycle()
            .delete_archive(whole, &VolumesAsked::default());
        let without_a_lifecycle =
            setup
                .workspaces
                .remove_archive(&setup.archives, whole.clone(), Mode::Change);
        let expiry = setup.unexpired(whole);

        assert!(
            matches!(deleted, Err(Error::CorruptRecord { .. })),
            "{unreadable}: {deleted:?}"
        );
        assert!(
            matches!(without_a_lifecycle, Err(Error::CorruptRecord { .. })),
            "{unreadable}: {without_a_lifecycle:?}"
        );
        assert!(
            matches!(expiry, Some(Unexpired::Unreadable { .. })),
            "{unreadable}: {expiry:?}"
        );
        assert!(tar.is_file(), "{unreadable}");
        assert!(!setup.pins_of(&earlier).is_empty(), "{unreadable}");
        write(&path, &record);
    }
}

#[test]
fn an_unreadable_record_that_is_no_other_half_keeps_no_archive() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let other = setup.base.join("archives/spike");
    fs::create_dir_all(&other).unwrap();
    write(other.join("archive.json"), "{ damaged");

    setup.assert_expires(&archive);
}

#[test]
fn an_archive_whose_stable_id_a_workspace_or_another_archive_has_stays() {
    let setup = fresh();
    let workspace = setup.create();
    let record = setup.base.join("state/triage.json");
    let live = fs::read_to_string(&record).unwrap();
    let archive = setup.archive();
    let services = setup.plant_service_data(&workspace);
    // A restore that stopped before it deleted the archive leaves both.
    write(&record, &live);
    assert_eq!(
        setup.unexpired(&archive),
        Some(Unexpired::UsedByWorkspace(name()))
    );

    write(&record, "{ damaged");
    let held = setup.unexpired(&archive);
    assert!(
        matches!(held, Some(Unexpired::Unreadable { .. })),
        "{held:?}"
    );
    fs::remove_file(&record).unwrap();

    let mut other = archive.clone();
    other.name = "spike".parse().unwrap();
    other.id = "0123456789abcdef0123456789abcdef"
        .to_owned()
        .try_into()
        .unwrap();
    let dir = setup.archives.dir_of(&other.name);
    fs::create_dir_all(&dir).unwrap();
    write(
        dir.join("archive.json"),
        serde_json::to_string(&other).unwrap(),
    );
    let ended = setup
        .lifecycle()
        .expire_archive(&archive, &VolumesAsked::default())
        .unwrap();
    assert!(
        matches!(&ended, Expired::Kept(Unexpired::UsedByArchive(name)) if *name == other.name),
        "{ended:?}"
    );
    assert!(services.join("postgres/PG_VERSION").is_file());
}

#[test]
fn an_archive_whose_branch_origin_lost_during_the_question_stays() {
    let setup = clones();
    let checkout = setup.create().checkouts[0].path.clone();
    commit(&checkout, "change.txt");
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    git(&checkout, &["fetch", "--quiet", "origin"]);
    let archive = setup.put_away();
    assert_eq!(setup.unexpired(&archive), None);
    git(&setup.fixture.origin, &["branch", "-D", "triage"]);
    advance_origin(&setup.fixture);
    setup.mirror_moves_on(&archive);

    let ended = setup
        .lifecycle()
        .expire_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(
        matches!(ended, Expired::Kept(Unexpired::Holds(_))),
        "{ended:?}"
    );
    assert!(!setup.mirror_pins(&archive).is_empty());
}

#[test]
fn an_expiry_stopped_after_each_step_finishes_on_the_next_clean() {
    for step in ["volumes", "unpinned"] {
        let setup = clones();
        let checkout = setup.merged();
        write(checkout.join(".git/info/exclude"), ".env\n");
        write(checkout.join(".env"), "SECRET=1\n");
        let archive = setup.put_away();
        stop_at(step);
        let stopped = setup
            .lifecycle()
            .expire_archive(&archive, &VolumesAsked::default());
        assert!(
            matches!(stopped, Err(Error::Unwritable { .. })),
            "{step}: {stopped:?}"
        );
        HOOK.with(|hook| *hook.borrow_mut() = None);
        assert_eq!(setup.archive_record().as_ref(), Some(&archive), "{step}");

        setup.assert_expires(&archive);
    }
}

#[test]
fn an_expiry_deletes_the_keychain_items_and_the_service_data_of_the_archive() {
    let setup = clones();
    let checkout = setup.merged();
    let workspace = setup.workspaces.store.read(&name()).unwrap().unwrap();
    let services = setup.plant_service_data(&workspace);
    assert!(checkout.is_dir());
    let archive = setup.put_away();
    let before = setup.lifecycle().archive_bytes(&archive);
    assert!(before > 0);
    setup.watch_archive_forget();

    let ended = setup
        .lifecycle()
        .with_forget(note_archive_forget)
        .expire_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(
        matches!(&ended, Expired::Ended(ArchiveDeleted::Done(removed)) if removed.secrets == 1),
        "{ended:?}"
    );
    assert_eq!(
        ARCHIVE_FORGOTTEN.with(|seen| seen.borrow().clone()),
        [(workspace.id.unwrap(), true)]
    );
    assert!(!services.exists());
    assert_eq!(setup.lifecycle().archive_bytes(&archive), 0);
}

#[test]
fn an_expiry_fails_busy_while_another_command_holds_the_lock() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let held = setup.runs.lock(&name()).unwrap();

    let ended = setup
        .lifecycle()
        .expire_archive(&archive, &VolumesAsked::default());

    assert!(matches!(ended, Err(Error::Busy { .. })), "{ended:?}");
    assert_eq!(setup.archive_record(), Some(archive));
    drop(held);
}
