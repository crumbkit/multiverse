//! Archives of a sparse checkout with work outside its folders.
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use super::*;

/// Commits three files in each of the folders `inside` and `outside` of `dir`.
/// Each has its own contents, so a partial clone lacks those it left out.
fn two_folders(dir: &Path) {
    for folder in ["inside", "outside"] {
        fs::create_dir_all(dir.join(folder)).unwrap();
        for file in ["a.txt", "b.txt", "c.txt"] {
            write(dir.join(folder).join(file), format!("{folder} {file}\n"));
        }
    }
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "--quiet", "-m", "Two folders"]);
}

fn only_inside(dir: &Path) {
    git(dir, &["sparse-checkout", "set", "--cone", "inside"]);
    assert!(!dir.join("outside").exists());
}

/// Edits, adds, stages and deletes files inside and outside the folders of the
/// sparse checkout at `checkout`.
fn work_in(checkout: &Path) {
    fs::create_dir_all(checkout.join("outside")).unwrap();
    write(checkout.join("inside/a.txt"), "edited\n");
    fs::remove_file(checkout.join("inside/b.txt")).unwrap();
    write(checkout.join("outside/a.txt"), "edited\n");
    write(checkout.join("outside/new.txt"), "new\n");
    write(checkout.join("outside/n\u{e9} \"w\".txt"), "named\n");
    write(checkout.join("outside/staged.txt"), "staged\n");
    git(checkout, &["add", "--sparse", "outside/staged.txt"]);
}

fn status(checkout: &Path) -> String {
    git(
        checkout,
        &["status", "--porcelain", "--untracked-files=all"],
    )
}

/// Archives the workspace of `setup`, whose checkout holds the work of
/// [`work_in`], restores it and checks that all of the work is back.
fn comes_back(setup: &Setup) {
    let checkout = setup.checkout();
    let before = status(&checkout);
    assert_eq!(
        before,
        " M inside/a.txt\n D inside/b.txt\n M outside/a.txt\nA  outside/staged.txt\n?? outside/new.txt\n?? \"outside/n\\303\\251 \\\"w\\\".txt\"\n"
    );
    setup.archive();
    assert!(!checkout.exists());
    setup.restore();
    assert_eq!(status(&checkout), before);
    for (file, text) in [
        ("inside/a.txt", "edited\n"),
        ("outside/a.txt", "edited\n"),
        ("outside/new.txt", "new\n"),
        ("outside/n\u{e9} \"w\".txt", "named\n"),
        ("outside/staged.txt", "staged\n"),
    ] {
        assert_eq!(fs::read_to_string(checkout.join(file)).unwrap(), text);
    }
    assert!(checkout.join("outside/b.txt").exists());
}

#[test]
fn the_work_outside_the_folders_of_a_sparse_checkout_comes_back_with_the_archive() {
    let setup = setup();
    setup.create();
    two_folders(&setup.checkout());
    only_inside(&setup.checkout());
    work_in(&setup.checkout());
    comes_back(&setup);
}

#[test]
fn a_forced_archive_leaves_out_a_repository_outside_the_folders_of_a_sparse_checkout() {
    let setup = setup();
    setup.create();
    let checkout = setup.checkout();
    two_folders(&checkout);
    only_inside(&checkout);
    work_in(&checkout);
    let nested = checkout.join("outside/nested");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    git(
        &nested,
        &["commit", "--quiet", "--allow-empty", "-m", "Nested"],
    );
    setup.archive_with(ArchiveOptions::new(true, false));
    setup.restore();
    assert!(!nested.exists());
    let edited = fs::read_to_string(checkout.join("outside/a.txt")).unwrap();
    assert_eq!(edited, "edited\n");
}
