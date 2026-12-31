//! An archive of a checkout whose submodule's folder holds another repository than
//! the one whose git directory the checkout keeps.

use super::*;
use crate::testing::{filter_runs, name_programs, replace_repository};

/// Makes a workspace of `kind` with the submodule `sub`, whose repository a
/// clone replaced, and returns it with the file that the clone's programs write.
/// The submodule has an edit, which its index hides when `hidden` is set.
fn with_other_repository(kind: Kind, hidden: bool) -> (Setup, PathBuf) {
    let setup = setup(kind);
    let book = setup.fixture.clone.join("book.txt");
    write(book, "committed\n");
    git(&setup.fixture.clone, &["add", "book.txt"]);
    git(&setup.fixture.clone, &["commit", "--quiet", "-m", "Book"]);
    git(
        &setup.fixture.clone,
        &["push", "--quiet", "origin", "HEAD:main"],
    );
    setup.create();
    add_submodule(&setup);
    let sub = setup.checkout().join("sub");
    let git_dir = replace_repository(&sub, &setup.fixture.origin);
    let ran = setup.base.join("ran");
    if hidden {
        git(&sub, &["update-index", "--skip-worktree", "book.txt"]);
    }
    name_programs(&git_dir, &ran);
    // An edit of the same length makes git read the file.
    write(sub.join("book.txt"), "committee\n");
    (setup, ran)
}

/// Checks that no program wrote the file `ran`.
fn none_ran(ran: &Path) {
    assert!(!ran.exists(), "git read the submodule's folder");
}

#[test]
fn a_clone_with_another_repository_in_the_folder_of_a_submodule_is_not_archived() {
    let (setup, ran) = with_other_repository(Kind::Clone, true);
    let planned = setup.planned(ArchiveOptions::default());
    none_ran(&ran);
    let text = refusal_text(planned);
    assert!(text.contains("SubmoduleReplaced"), "{text}");
    assert!(setup.record().is_none());
}

#[test]
fn a_worktree_with_another_repository_in_the_folder_of_a_submodule_is_not_archived() {
    let (setup, ran) = with_other_repository(Kind::Worktree, true);
    let planned = setup.planned(force());
    none_ran(&ran);
    let text = refusal_text(planned);
    assert!(text.contains("Unusable") && text.contains("sub"), "{text}");
}

#[test]
fn force_records_a_submodule_whose_folder_holds_another_repository_as_lost() {
    let (setup, ran) = with_other_repository(Kind::Clone, true);
    write(setup.checkout().join("draft.txt"), "draft\n");
    let archive = setup.archive_with(force());
    none_ran(&ran);
    let lost = format!("{archive:?}");
    assert!(
        lost.contains("holds another repository than the checkout expects"),
        "{lost}"
    );
    setup.restore_with(true);
    assert!(setup.checkout().join("draft.txt").is_file());
}

#[test]
fn the_tree_of_the_working_files_names_a_submodule_by_its_commit_alone() {
    let (setup, ran) = with_other_repository(Kind::Clone, false);
    let (checkout, index) = (setup.checkout(), setup.base.join("index"));
    write(checkout.join("draft.txt"), "draft\n");
    let recorded = git(&checkout, &["rev-parse", ":sub"]);
    let trees = Git.wip_trees(&checkout, &index, &[]).unwrap();
    none_ran(&ran);
    let names = |path: &str| {
        git(
            &checkout,
            &["rev-parse", &format!("{}:{path}", trees.worktree)],
        )
    };
    assert_eq!(names("sub"), recorded);
    assert!(!names("draft.txt").is_empty());
    filter_runs(&checkout.join("sub"), &ran);
}

#[test]
fn the_working_files_of_a_partial_clone_are_stored_without_a_look_into_a_submodule() {
    let (setup, ran) = with_other_repository(Kind::Clone, false);
    let (checkout, index) = (setup.checkout(), setup.base.join("index"));
    git(&checkout, &["config", "remote.origin.promisor", "true"]);
    write(checkout.join("draft.txt"), "draft\n");
    git(&checkout, &["add", "draft.txt"]);
    let object = git(&checkout, &["rev-parse", ":draft.txt"]);
    let (folder, name) = object.trim().split_at(2);
    let object = checkout.join(".git/objects").join(folder).join(name);
    fs::remove_file(&object).unwrap();
    Git.wip_trees(&checkout, &index, &[]).unwrap();
    none_ran(&ran);
    assert!(object.is_file());
    filter_runs(&checkout.join("sub"), &ran);
}

/// Returns the mode of the entry at `path` in the tree of the working files of the
/// checkout, or an empty text when the tree has none.
fn staged_mode(setup: &Setup, path: &str) -> String {
    let (checkout, index) = (setup.checkout(), setup.base.join("index"));
    let trees = Git.wip_trees(&checkout, &index, &[]).unwrap();
    let entry = git(&checkout, &["ls-tree", &trees.worktree, path]);
    entry
        .split(' ')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[test]
fn the_tree_of_the_working_files_holds_what_stands_in_the_place_of_a_submodule() {
    let setup = setup(Kind::Clone);
    setup.create();
    add_submodule(&setup);
    let sub = setup.checkout().join("sub");
    assert_eq!(staged_mode(&setup, "sub"), "160000");
    fs::remove_dir_all(&sub).unwrap();
    assert_eq!(staged_mode(&setup, "sub"), "");
    fs::create_dir(&sub).unwrap();
    assert_eq!(staged_mode(&setup, "sub"), "160000");
    fs::remove_dir(&sub).unwrap();
    write(&sub, "a file\n");
    assert_eq!(staged_mode(&setup, "sub"), "100644");
    fs::remove_file(&sub).unwrap();
    std::os::unix::fs::symlink("elsewhere", &sub).unwrap();
    assert_eq!(staged_mode(&setup, "sub"), "120000");
}

#[test]
fn a_submodule_folder_that_comes_back_before_any_command_of_the_staging_is_not_read() {
    for sparse in [false, true] {
        comes_back_during_the_staging(sparse);
    }
}

/// Puts the folder of a submodule back before each git command of the staging in
/// turn, and checks that none reads it. With `sparse`, a sparse checkout leaves the
/// submodule out.
fn comes_back_during_the_staging(sparse: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let (setup, ran) = with_other_repository(Kind::Clone, false);
    let (sub, aside) = (setup.checkout().join("sub"), setup.base.join("aside"));
    // git reads the folder of a submodule with a file `.git` in more commands.
    let planted = setup.base.join("planted");
    fs::rename(sub.join(".git"), &planted).unwrap();
    name_programs(&planted, &ran);
    write(sub.join(".git"), format!("gitdir: {}\n", planted.display()));
    fs::rename(&sub, &aside).unwrap();
    let before = git(&setup.checkout(), &["ls-files", "-s", "sub"]);
    if sparse {
        // git takes such a mark away when the folder is there again.
        git(
            &setup.checkout(),
            &["config", "core.sparseCheckout", "true"],
        );
        let left_out = ["update-index", "--skip-worktree", "sub"];
        git(&setup.checkout(), &left_out);
    }
    let nested = setup.checkout().join("nested");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    git(
        &nested,
        &["commit", "--quiet", "--allow-empty", "-m", "Nested"],
    );
    // This git puts the folder back before its command with the number in `at`.
    let (programs, count) = (setup.base.join("programs"), setup.base.join("count"));
    fs::create_dir(&programs).unwrap();
    let path = std::env::var("PATH").unwrap();
    let script = format!(
        "#!/bin/sh\nPATH='{path}'\necho x >> '{count}'\nif [ $(grep -c x '{count}') = \"$at\" ]; then mv '{aside}' '{sub}'; fi\nexec git \"$@\"\n",
        count = count.display(),
        aside = aside.display(),
        sub = sub.display()
    );
    write(programs.join("git"), script);
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(programs.join("git"), mode).unwrap();
    let path = format!("{}:{path}", programs.display());
    let index = setup.base.join("index");
    let (mut at, mut last) = (1, None);
    loop {
        write(&count, "");
        let number = at.to_string();
        crate::git::with_env(&[("PATH", &path), ("at", &number)], || {
            // A command can refuse a folder that changed under it.
            let trees = Git.wip_trees(&setup.checkout(), &index, &["book.txt".to_owned()]);
            if !sub.exists() {
                last = Some(trees.unwrap().worktree);
            }
        });
        assert!(!ran.exists(), "command {at} read the submodule's folder");
        if !sub.exists() {
            break;
        }
        fs::rename(&sub, &aside).unwrap();
        at += 1;
    }
    assert!(at > 10, "the staging ran {at} commands");
    // A submodule that the sparse checkout leaves out stays in the commit.
    let listed = git(&setup.checkout(), &["ls-tree", &last.unwrap(), "sub"]);
    let commit = before.split_whitespace().nth(1).unwrap();
    assert_eq!(listed.contains(commit), sparse, "{listed}");
    fs::rename(&aside, &sub).unwrap();
    filter_runs(&sub, &ran);
}

#[test]
fn a_submodule_whose_git_entry_is_no_repository_is_named_and_force_archives_beside_it() {
    let head = |entry: &Path| {
        fs::create_dir(entry).unwrap();
        write(entry.join("HEAD"), "ref: refs/heads/main\n");
    };
    let entries: [&dyn Fn(&Path); 4] = [
        &|entry| fs::create_dir(entry).unwrap(),
        &|entry| std::os::unix::fs::symlink("gone", entry).unwrap(),
        &head,
        &|entry| {
            head(entry);
            fs::create_dir(entry.join("refs")).unwrap();
        },
    ];
    for make in entries {
        let setup = setup(Kind::Clone);
        setup.create();
        add_submodule(&setup);
        let sub = setup.checkout().join("sub");
        write(sub.join("work.txt"), "mine\n");
        fs::remove_file(sub.join(".git")).unwrap();
        make(&sub.join(".git"));
        write(setup.checkout().join("draft.txt"), "draft\n");
        let text = refusal_text(setup.planned(ArchiveOptions::default()));
        assert_eq!(text.matches("SubmoduleDamaged(\"sub\")").count(), 1);
        assert!(!text.contains("Repository(\"sub\")"), "{text}");
        assert!(text.contains("sub/work.txt"), "{text}");
        assert!(!text.contains("sub/.git"), "{text}");
        // The list of what the forced archive loses.
        let archive = format!("{:?}", setup.archive_with(force()));
        for lost in ["the .git of \\\"sub\\\" is no repository", "sub/work.txt"] {
            assert!(archive.contains(lost), "{lost}: {archive}");
        }
        setup.restore_with(true);
        assert!(setup.checkout().join("draft.txt").is_file());
    }
}

#[test]
fn force_records_the_stash_entries_of_a_submodule_with_another_repository_as_lost() {
    let (setup, ran) = with_other_repository(Kind::Clone, false);
    let sub = setup.checkout().join("sub");
    git(&sub, &["stash", "push", "--quiet"]);
    let stash = git(&sub, &["rev-parse", "refs/stash"]);
    write(sub.join("book.txt"), "committee\n");
    fs::remove_file(&ran).unwrap();
    let archive = format!("{:?}", setup.archive_with(force()));
    none_ran(&ran);
    assert!(archive.contains(&stash.trim()[..12]), "{archive}");
}
