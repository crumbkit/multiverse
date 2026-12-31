//! The tests of which repository mxv reads in the folder of a submodule: the one
//! whose git directory the checkout keeps, and no other.

use std::fs;
use std::path::{Path, PathBuf};

use super::clone_tests::{FORCE, NOTHING, Setup, plan, removed};
use super::hidden_repository_tests::with_own_git_directory;
use super::hidden_work_tests::{
    EVERYTHING, WORKSPACE, refusal, removed_plan_is_ready, stash_in, with_library,
};
use crate::backend::{Backend as _, Files, FindsRewritten as _, Unread};
use crate::git::{Git, with_env};
use crate::testing::{filter_runs, git, name_programs, replace_repository, write};
use crate::workspaces::{Allow, RemovalPlan};

/// Puts another repository in the folder of the submodule `library` of a
/// checkout, in a setup with the given root, and returns its git directory.
type Replace = fn(&Path, &Path) -> PathBuf;

/// Each repository that the checkout keeps no git directory for, with what mxv
/// says about the submodule.
const OTHERS: [(Replace, &str); 3] = [
    (
        |root, checkout| replace_repository(&checkout.join("library"), &root.join("library.git")),
        r#"the folder "library" holds another repository than the checkout expects"#,
    ),
    (
        |_, checkout| with_own_git_directory(checkout).join(".git"),
        r#""library" keeps its git directory in its own folder"#,
    ),
    (
        |root, checkout| {
            let folder = checkout.join("library");
            fs::remove_dir_all(&folder).unwrap();
            fs::remove_dir_all(checkout.join(".git/modules/library")).unwrap();
            git(root, &["clone", "--quiet", "library.git", "person"]);
            let add = ["worktree", "add", "--quiet", "--detach"];
            let folder = folder.to_str().unwrap();
            git(&root.join("person"), &[&add[..], &[folder]].concat());
            root.join("person/.git")
        },
        r#"the git directory of "library" is outside the checkout's"#,
    ),
];

/// Leave to delete commits, and none to discard changes.
const UNMERGED: Allow = Allow {
    discard_changes: false,
    delete_unmerged: true,
};

/// Returns a setup, its checkout, whose submodule `library` `replace` replaced,
/// and the file that the programs of that repository write.
fn with_other(replace: Replace) -> (Setup, PathBuf, PathBuf) {
    let (setup, checkout) = with_library();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    let git_dir = replace(&root, &checkout);
    let ran = root.join("ran");
    name_programs(&git_dir, &ran);
    // An edit of the same length makes git read the file.
    write(checkout.join("library/book.txt"), "committee\n");
    (setup, checkout, ran)
}

/// Checks that no program wrote the file `ran`.
fn none_ran(ran: &Path) {
    assert!(!ran.exists(), "git read the submodule's folder");
}

#[test]
fn the_changes_of_a_checkout_leave_out_a_submodule_whose_folder_holds_another_repository() {
    for (replace, says) in OTHERS {
        let (_setup, checkout, ran) = with_other(replace);
        let changes = Git.changes(&checkout).unwrap();
        none_ran(&ran);
        assert_eq!(changes.changed, Vec::<String>::new());
        let [unread] = &changes.unread[..] else {
            panic!("{changes:?}");
        };
        assert_eq!(unread.uncounted().as_deref(), Some(says));
    }
}

#[test]
fn a_removal_with_another_repository_in_the_folder_of_a_submodule_needs_every_leave() {
    for (replace, says) in OTHERS {
        let (setup, checkout, ran) = with_other(replace);
        for allow in [NOTHING, FORCE] {
            let refused = plan(&setup, WORKSPACE, allow);
            none_ran(&ran);
            let RemovalPlan::Unpushed {
                commits: 0, unread, ..
            } = refused
            else {
                panic!("{refused:?}");
            };
            assert_eq!(unread.len(), 1, "{unread:?}");
            assert!(unread[0].to_string().ends_with(says), "{}", unread[0]);
        }
        let refused = plan(&setup, WORKSPACE, UNMERGED);
        let RemovalPlan::Dirty { changes, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!(changes[0].ends_with(says), "{changes:?}");
        let removal = removed(&setup, WORKSPACE, EVERYTHING);
        none_ran(&ran);
        let [warning] = removal.warnings.try_into().unwrap();
        assert!(warning.contains("cannot tell which changes"), "{warning}");
        assert!(warning.contains(says), "{warning}");
        assert!(!checkout.exists());
    }
}

#[test]
fn another_repository_in_the_folder_of_a_submodule_of_a_submodule_is_not_read() {
    let (setup, checkout) = with_library();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    let shelf = checkout.join("library/shelf");
    let git_dir = replace_repository(&shelf, &root.join("shelf.git"));
    let ran = root.join("ran");
    name_programs(&git_dir, &ran);
    write(shelf.join("book.txt"), "committee\n");
    let refused = plan(&setup, WORKSPACE, FORCE);
    none_ran(&ran);
    let RemovalPlan::Unpushed { unread, .. } = refused else {
        panic!("{refused:?}");
    };
    let says = r#"the folder "library/shelf" holds another repository than the checkout expects"#;
    assert!(unread[0].to_string().ends_with(says), "{unread:?}");
}

/// Makes the filter `case` of the configuration that `args` name turn an edit of
/// `book.txt` back into the committed text.
fn undo_edit(dir: &Path, args: &[&str]) {
    let set = [args, &["filter.case.clean", "tr A-Z a-z"]].concat();
    git(dir, &[&["config"][..], &set].concat());
}

#[test]
fn a_filter_of_the_git_directory_that_the_checkout_keeps_decides_what_changed() {
    let absorbed = |checkout: &Path| {
        with_own_git_directory(checkout);
        git(checkout, &["submodule", "--quiet", "absorbgitdirs"]);
    };
    let places: [&dyn Fn(&Path); 2] = [&|_: &Path| {}, &absorbed];
    for place in places {
        let (setup, checkout) = with_library();
        place(&checkout);
        let library = checkout.join("library");
        let attributes = checkout.join(".git/modules/library/info/attributes");
        write(attributes, "book.txt filter=case\n");
        write(library.join("book.txt"), "COMMITTED\n");
        assert_eq!(
            refusal(&setup),
            ["app:  M library/book.txt", "app:  M library"]
        );
        undo_edit(&library, &[]);
        assert_eq!(
            Git.changes(&checkout).unwrap().changed,
            Vec::<String>::new()
        );
        removed_plan_is_ready(&setup);
    }
}

#[test]
fn a_filter_of_the_persons_own_configuration_decides_what_changed_in_a_submodule() {
    let (setup, checkout) = with_library();
    let home = setup.fixture.dir.path().canonicalize().unwrap();
    let config = home.join(".gitconfig").display().to_string();
    let attributes = home.join("attributes");
    write(&attributes, "book.txt filter=case\n");
    let file = ["--file", config.as_str()];
    let attributes = attributes.display().to_string();
    undo_edit(&home, &file);
    git(
        &home,
        &[
            &["config"][..],
            &file,
            &["core.attributesFile", &attributes],
        ]
        .concat(),
    );
    write(checkout.join("library/book.txt"), "COMMITTED\n");
    let home = home.display().to_string();
    with_env(&[("HOME", &home), ("GIT_CONFIG_GLOBAL", &config)], || {
        removed_plan_is_ready(&setup);
    });
}

#[test]
fn the_changes_of_a_checkout_name_a_submodule_with_an_untracked_file_whatever_git_shows() {
    for submodule in ["library", "library/shelf"] {
        let (_setup, checkout) = with_library();
        let dir = checkout.join(submodule);
        git(&dir, &["config", "status.showUntrackedFiles", "no"]);
        write(dir.join("new.txt"), "mine\n");
        let changes = Git.changes(&checkout).unwrap();
        assert_eq!(changes.changed, [" M library"]);
    }
}

#[test]
fn the_changes_of_a_submodule_of_a_partial_clone_fetch_nothing() {
    use std::os::unix::fs::PermissionsExt as _;
    let (setup, checkout) = with_library();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    let library = checkout.join("library");
    let object = git(&library, &["rev-parse", "HEAD:book.txt"]);
    let (folder, name) = object.trim().split_at(2);
    let objects = checkout.join(".git/modules/library/objects");
    fs::remove_file(objects.join(folder).join(name)).unwrap();
    let (program, ran) = (root.join("pack"), root.join("ran"));
    write(
        &program,
        format!("#!/bin/sh\necho pack >> '{}'\nexit 1\n", ran.display()),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for (key, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", program.to_str().unwrap()),
        // git reads the committed text before it converts the line ends.
        ("core.autocrlf", "true"),
    ] {
        git(&library, &["config", key, value]);
    }
    write(library.join("book.txt"), "commits\r\n\n");
    let changes = Git.changes(&checkout);
    none_ran(&ran);
    if let Ok(changes) = changes {
        assert_eq!(changes.changed, [" M library"]);
    }
}

/// Makes a commit on the branch `draft` of the submodule `library`, and a stash
/// entry.
fn commit_and_stash(checkout: &Path) {
    let library = checkout.join("library");
    git(&library, &["checkout", "--quiet", "-b", "draft"]);
    git(
        &library,
        &["commit", "--quiet", "--allow-empty", "-m", "Mine"],
    );
    git(&library, &["checkout", "--quiet", "--detach", "HEAD~"]);
    write(library.join("book.txt"), "stashed\n");
    git(&library, &["stash", "push", "--quiet"]);
}

/// Changes what the folder of the submodule `library` holds, given the folder of the
/// setup and the checkout.
type Placed<'a> = dyn Fn(&Path, &Path) + 'a;

/// Puts a linked worktree of another repository into the folder of the submodule
/// `library`.
fn link_other(root: &Path, checkout: &Path) {
    let folder = checkout.join("library");
    fs::remove_dir_all(&folder).unwrap();
    git(root, &["clone", "--quiet", "library.git", "person"]);
    let add = ["worktree", "add", "--quiet", "--detach"];
    let folder = folder.to_str().unwrap();
    git(&root.join("person"), &[&add[..], &[folder]].concat());
}

#[test]
fn the_commits_that_a_checkout_keeps_for_a_submodule_are_read_where_the_checkout_keeps_them() {
    let clone = |root: &Path, checkout: &Path| {
        replace_repository(&checkout.join("library"), &root.join("library.git"));
    };
    let unnamed = |root: &Path, checkout: &Path| {
        clone(root, checkout);
        let kept = checkout.join(".git/modules/library");
        git(
            &kept,
            &["--work-tree=.", "config", "--unset", "core.worktree"],
        );
    };
    let deinit = |_: &Path, checkout: &Path| {
        let deinit = ["submodule", "--quiet", "deinit", "--force", "library"];
        git(checkout, &deinit);
    };
    let replaced = "whose folder holds another repository";
    let places: [(&Placed<'_>, Files, &str); 4] = [
        (&clone, Files::Replaced, replaced),
        (&link_other, Files::Replaced, replaced),
        (&unnamed, Files::Replaced, replaced),
        (&deinit, Files::Gone, "whose files are gone"),
    ];
    for (place, files, clause) in places {
        let (setup, checkout) = with_library();
        let root = setup.fixture.dir.path().canonicalize().unwrap();
        commit_and_stash(&checkout);
        place(&root, &checkout);
        let stash = format!("app: the submodule library, {clause}, holds 1 stash entry");
        let refused = plan(&setup, WORKSPACE, UNMERGED);
        let RemovalPlan::Dirty { changes, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(changes[0], stash);
        let RemovalPlan::Unpushed { held, .. } = plan(&setup, WORKSPACE, FORCE) else {
            panic!("no commit stops the removal");
        };
        let [one] = &held[..] else {
            panic!("{held:?}");
        };
        assert_eq!((one.path.as_str(), one.files), ("library", files));
        assert_eq!(one.dir, checkout.join(".git/modules/library"));
        let text = format!("in refs/heads/draft of the submodule library, {clause}");
        assert!(one.texts()[0].ends_with(&text), "{:?}", one.texts());
    }
}

#[test]
fn the_commits_of_a_submodule_are_read_in_its_folder_when_the_folder_leads_to_them() {
    let linked = |checkout: &Path| {
        let library = checkout.join("library");
        let kept = checkout.join(".git/modules/library");
        fs::remove_dir_all(&library).unwrap();
        let add = ["--work-tree=.", "worktree", "add", "--quiet", "--detach"];
        git(&kept, &[&add[..], &[library.to_str().unwrap()]].concat());
    };
    let places: [&dyn Fn(&Path); 2] = [&|_: &Path| {}, &linked];
    for place in places {
        let (setup, checkout) = with_library();
        git(
            &checkout.join("library"),
            &["branch", "--quiet", "--no-track", "draft"],
        );
        let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Mine"];
        let commit = git(&checkout.join("library"), &commit);
        git(
            &checkout.join("library"),
            &["update-ref", "refs/heads/draft", commit.trim()],
        );
        place(&checkout);
        let held = Git
            .held_commits(Some(&checkout), &[], &setup.workspaces.host)
            .unwrap();
        let [one] = &held[..] else {
            panic!("{held:?}");
        };
        assert_eq!(
            (one.files, &one.dir),
            (Files::Present, &checkout.join("library"))
        );
    }
}

#[test]
fn a_removal_names_the_stash_entries_of_a_repository_whose_changes_it_does_not_read() {
    for (replace, says) in &OTHERS[..2] {
        let (setup, checkout, ran) = with_other(*replace);
        let library = checkout.join("library");
        stash_in(&library);
        write(library.join("book.txt"), "committee\n");
        fs::remove_file(&ran).unwrap();
        for allow in [NOTHING, UNMERGED] {
            let refused = plan(&setup, WORKSPACE, allow);
            none_ran(&ran);
            let RemovalPlan::Dirty { changes, .. } = refused else {
                panic!("{refused:?}");
            };
            let stash = "app: the submodule library holds 1 stash entry";
            assert_eq!(changes[0], stash);
            assert!(changes.iter().any(|one| one.ends_with(says)), "{changes:?}");
        }
        let refused = plan(&setup, WORKSPACE, FORCE);
        assert!(
            matches!(refused, RemovalPlan::Unpushed { .. }),
            "{refused:?}"
        );
        filter_runs(&library, &ran);
    }
}

/// Puts an entry `.git` that is no repository in the folder of a submodule.
type Damage = fn(&Path);

/// Each entry `.git` that is no repository, and in which git answers for the
/// checkout around it.
const DAMAGED: [Damage; 4] = [
    |entry| fs::create_dir(entry).unwrap(),
    |entry| std::os::unix::fs::symlink("gone", entry).unwrap(),
    |entry| {
        fs::create_dir(entry).unwrap();
        write(entry.join("HEAD"), "ref: refs/heads/main\n");
    },
    |entry| {
        fs::create_dir_all(entry.join("refs/heads")).unwrap();
        write(entry.join("HEAD"), "ref: refs/heads/main\n");
        write(entry.join("config"), "[core]\n\tbare = false\n");
    },
];

/// Returns a setup and its checkout, whose submodule `library` has an edited and a
/// new file and the entry `.git` that `damage` makes.
fn with_damaged(damage: Damage) -> (Setup, PathBuf) {
    let (setup, checkout) = with_library();
    let library = checkout.join("library");
    write(library.join("book.txt"), "an edit\n");
    write(library.join("draft.txt"), "a draft\n");
    fs::remove_file(library.join(".git")).unwrap();
    damage(&library.join(".git"));
    (setup, checkout)
}

/// What mxv says about such a submodule.
const DAMAGED_SAYS: &str = r#"the .git of "library" is no repository"#;

#[test]
fn a_submodule_whose_git_entry_is_no_repository_stops_no_reading_of_the_checkout() {
    for damage in DAMAGED {
        let (_setup, checkout) = with_damaged(damage);
        write(checkout.join("new.txt"), "mine\n");
        let changes = Git.changes(&checkout).unwrap();
        assert_eq!(changes.changed, ["?? new.txt"]);
        let damaged = Unread::SubmoduleDamaged("library".to_owned());
        assert_eq!(changes.unread, [damaged]);
        let uncounted = changes.unread[0].uncounted();
        assert_eq!(uncounted.as_deref(), Some(DAMAGED_SAYS));
    }
}

#[test]
fn a_removal_names_the_files_of_a_submodule_whose_git_entry_is_no_repository() {
    for damage in DAMAGED {
        let (setup, checkout) = with_damaged(damage);
        let refused = plan(&setup, WORKSPACE, UNMERGED);
        let RemovalPlan::Dirty {
            changes,
            uncounted_submodule: true,
            ..
        } = refused
        else {
            panic!("{refused:?}");
        };
        for file in ["library/book.txt", "library/draft.txt"] {
            assert!(changes.iter().any(|one| one.ends_with(file)), "{changes:?}");
        }
        let inside = changes
            .iter()
            .any(|one| one.ends_with("library/.git") || one.contains("library/.git/"));
        assert!(!inside, "{changes:?}");
        let named = changes.iter().filter(|one| one.ends_with(DAMAGED_SAYS));
        assert_eq!(named.count(), 1, "{changes:?}");
        for allow in [NOTHING, FORCE] {
            let refused = plan(&setup, WORKSPACE, allow);
            let RemovalPlan::Unpushed { unread, .. } = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(unread, [Unread::SubmoduleDamaged("library".to_owned())]);
        }
        let removal = removed(&setup, WORKSPACE, EVERYTHING);
        let [warning] = removal.warnings.try_into().unwrap();
        assert!(warning.contains("which changes and commits"), "{warning}");
        assert!(!checkout.exists());
    }
}

#[test]
fn a_checkout_keeps_the_worktrees_and_submodules_below_it_and_no_other_repository() {
    let (setup, checkout) = with_library();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    let add = |dir: &Path, folder: &Path| {
        let add = ["worktree", "add", "--quiet", "--detach"];
        git(dir, &[&add[..], &[folder.to_str().unwrap()]].concat());
    };
    let library = checkout.join("library");
    let (own, inner) = (checkout.join("trees/own"), library.join("trees/inner"));
    add(&checkout, &own);
    add(&library, &inner);
    for folder in [&own, &library, &library.join("shelf"), &inner] {
        assert!(Git.kept(&checkout, folder).unwrap().is_some(), "{folder:?}");
    }
    git(&root, &["clone", "--quiet", "library.git", "person"]);
    let other = checkout.join("trees/other");
    add(&root.join("person"), &other);
    let clone = checkout.join("trees/clone");
    let from = root.join("library.git").display().to_string();
    git(&root, &["clone", "--quiet", &from, clone.to_str().unwrap()]);
    for folder in [&other, &clone] {
        assert!(Git.kept(&checkout, folder).unwrap().is_none(), "{folder:?}");
    }
    // Another repository in the folder of a worktree is not the worktree.
    fs::remove_dir_all(&own).unwrap();
    git(&root, &["clone", "--quiet", &from, own.to_str().unwrap()]);
    assert!(Git.kept(&checkout, &own).unwrap().is_none());
}
