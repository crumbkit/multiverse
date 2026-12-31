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
