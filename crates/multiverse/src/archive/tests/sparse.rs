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

/// Makes the clone of `setup` a sparse partial clone, which lacks the contents
/// of the files outside its folder.
fn make_partial(setup: &Setup) {
    let source = &setup.fixture.clone;
    let origin = &setup.fixture.origin;
    two_folders(source);
    git(source, &["push", "--quiet", "origin", "HEAD:main"]);
    git(origin, &["config", "uploadpack.allowFilter", "true"]);
    let root = source.parent().unwrap();
    fs::rename(source, root.join("whole")).unwrap();
    let url = format!("file://{}", origin.display());
    let partial = ["clone", "--quiet", "--filter=blob:none", "--sparse"];
    let made = [&partial[..], &[url.as_str(), source.to_str().unwrap()]].concat();
    git(root, &made);
    only_inside(source);
}

/// Moves the origin of `setup` away, so git can fetch nothing.
fn take_origin_away(setup: &Setup) {
    let origin = &setup.fixture.origin;
    fs::rename(origin, origin.with_file_name("away.git")).unwrap();
}

/// Archives the workspace of `setup`, whose checkout holds the work of
/// [`work_in`], runs `meanwhile`, restores it and checks that all of the work
/// is back. The unchanged files outside the sparse folders are there when
/// `whole` is set, and are left out otherwise.
fn comes_back(setup: &Setup, whole: bool, meanwhile: impl FnOnce()) {
    let checkout = setup.checkout();
    let before = status(&checkout);
    assert_eq!(
        before,
        " M inside/a.txt\n D inside/b.txt\n M outside/a.txt\nA  outside/staged.txt\n?? outside/new.txt\n?? \"outside/n\\303\\251 \\\"w\\\".txt\"\n"
    );
    setup.archive();
    assert!(!checkout.exists());
    meanwhile();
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
    assert_eq!(checkout.join("outside/b.txt").exists(), whole);
}

#[test]
fn the_work_outside_the_folders_of_a_sparse_checkout_comes_back_with_the_archive() {
    for kind in [Kind::Worktree, Kind::Clone] {
        let setup = setup(kind);
        setup.create();
        two_folders(&setup.checkout());
        only_inside(&setup.checkout());
        work_in(&setup.checkout());
        comes_back(&setup, true, || {});
    }
}

#[test]
fn the_work_comes_back_to_a_worktree_of_a_sparse_repository_which_stays_as_it_is() {
    let setup = setup(Kind::Worktree);
    let source = &setup.fixture.clone;
    two_folders(source);
    git(source, &["push", "--quiet", "origin", "HEAD:main"]);
    // These settings are in the configuration that the worktrees share.
    git(source, &["config", "core.sparseCheckout", "true"]);
    git(source, &["config", "core.sparseCheckoutCone", "true"]);
    fs::create_dir_all(source.join(".git/info")).unwrap();
    write(
        source.join(".git/info/sparse-checkout"),
        "/*\n!/*/\n/inside/\n",
    );
    git(source, &["read-tree", "-m", "-u", "HEAD"]);
    assert!(!source.join("outside").exists());
    setup.create();
    assert!(!setup.checkout().join("outside").exists());
    work_in(&setup.checkout());
    let settings = || {
        let sparse = git(source, &["sparse-checkout", "list"]);
        let extension = git(source, &["config", "--get-regexp", "^(extensions|core)[.]"]);
        (sparse, extension)
    };
    let before = settings();
    comes_back(&setup, false, || {});
    assert_eq!(settings(), before);
    assert_eq!(status(source), "");
    assert!(!source.join("outside").exists());
}

#[test]
fn the_work_comes_back_to_a_worktree_of_a_sparse_partial_clone_without_its_origin() {
    let setup = setup(Kind::Worktree);
    make_partial(&setup);
    setup.create();
    work_in(&setup.checkout());
    comes_back(&setup, false, || take_origin_away(&setup));
    let missing = ["rev-list", "--objects", "--missing=print", "HEAD"];
    let listed = git(&setup.fixture.clone, &missing);
    assert!(listed.lines().any(|line| line.starts_with('?')), "{listed}");
}

#[test]
fn a_forced_archive_leaves_out_a_repository_outside_the_folders_of_a_sparse_checkout() {
    let setup = setup(Kind::Clone);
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

#[test]
fn staged_changes_to_files_that_were_never_on_disk_come_back_without_the_origin() {
    for staged in [
        &["reset", "--quiet", "--soft", "HEAD~1"][..],
        &["mv", "--sparse", "outside/a.txt", "outside/moved.txt"],
    ] {
        let setup = setup(Kind::Worktree);
        make_partial(&setup);
        setup.create();
        let checkout = setup.checkout();
        git(&checkout, staged);
        write(checkout.join("inside/a.txt"), "edited\n");
        let before = status(&checkout);
        assert!(before.contains("outside/"), "{before}");
        setup.archive();
        take_origin_away(&setup);
        setup.restore();
        assert_eq!(status(&checkout), before);
        assert!(!checkout.join("outside").exists());
        let edited = fs::read_to_string(checkout.join("inside/a.txt")).unwrap();
        assert_eq!(edited, "edited\n");
    }
}

#[test]
fn a_file_that_differs_from_the_index_alone_comes_back() {
    let setup = setup(Kind::Worktree);
    make_partial(&setup);
    setup.create();
    let checkout = setup.checkout();
    fs::create_dir_all(checkout.join("outside")).unwrap();
    write(checkout.join("outside/a.txt"), "staged\n");
    git(&checkout, &["add", "--sparse", "outside/a.txt"]);
    write(checkout.join("outside/a.txt"), "outside a.txt\n");
    write(checkout.join("outside/b.txt"), "outside b.txt\n");
    let unstage = ["rm", "--quiet", "--cached", "--sparse", "outside/b.txt"];
    git(&checkout, &unstage);
    let before = status(&checkout);
    assert_eq!(
        before,
        "MM outside/a.txt\nD  outside/b.txt\n?? outside/b.txt\n"
    );
    setup.archive();
    take_origin_away(&setup);
    setup.restore();
    assert_eq!(status(&checkout), before);
    for file in ["a.txt", "b.txt"] {
        let text = fs::read_to_string(checkout.join("outside").join(file)).unwrap();
        assert_eq!(text, format!("outside {file}\n"));
    }
    assert!(!checkout.join("outside/c.txt").exists());
}

/// Returns the file that holds the object `id` in the clone of `setup`.
fn object_file(setup: &Setup, id: &str) -> PathBuf {
    let (folder, file) = id.split_at(2);
    setup
        .fixture
        .clone
        .join(".git/objects")
        .join(folder)
        .join(file)
}

#[test]
fn a_file_that_equals_a_staged_object_the_clone_lacks_comes_back_without_the_origin() {
    let setup = setup(Kind::Worktree);
    make_partial(&setup);
    setup.create();
    let checkout = setup.checkout();
    git(&checkout, &["reset", "--quiet", "--soft", "HEAD~1"]);
    fs::create_dir_all(checkout.join("outside")).unwrap();
    write(checkout.join("outside/a.txt"), "outside a.txt\n");
    // git reads a file again that is as new as the index. An older one that
    // equals its entry is recorded so, and nothing is stored for it.
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_hours(1);
    let file = fs::File::options()
        .write(true)
        .open(checkout.join("outside/a.txt"))
        .unwrap();
    file.set_modified(hour_ago).unwrap();
    drop(file);
    git(&checkout, &["update-index", "--refresh"]);
    let before = status(&checkout);
    let id = git(&checkout, &["hash-object", "outside/a.txt"]);
    assert!(!object_file(&setup, id.trim()).exists());
    take_origin_away(&setup);
    setup.archive();
    setup.restore();
    assert_eq!(status(&checkout), before);
    let text = fs::read_to_string(checkout.join("outside/a.txt")).unwrap();
    assert_eq!(text, "outside a.txt\n");
    assert!(!checkout.join("outside/b.txt").exists());
}

#[test]
fn a_directory_or_a_link_in_place_of_a_file_the_clone_lacks_comes_back() {
    let setup = setup(Kind::Worktree);
    make_partial(&setup);
    setup.create();
    let checkout = setup.checkout();
    git(&checkout, &["reset", "--quiet", "--soft", "HEAD~1"]);
    let outside = checkout.join("outside");
    fs::create_dir_all(outside.join("a.txt")).unwrap();
    write(outside.join("a.txt/deep"), "deep\n");
    std::os::unix::fs::symlink("nowhere", outside.join("b.txt")).unwrap();
    write(outside.join("c.txt"), "outside c.txt\n");
    // The clone lacks the staged contents of all three.
    for file in ["a.txt", "b.txt", "c.txt"] {
        let entry = git(
            &checkout,
            &["ls-files", "--stage", &format!("outside/{file}")],
        );
        let id = entry.split(' ').nth(1).unwrap();
        assert!(!object_file(&setup, id).exists());
    }
    setup.archive();
    take_origin_away(&setup);
    setup.restore();
    let deep = fs::read_to_string(outside.join("a.txt/deep")).unwrap();
    assert_eq!(deep, "deep\n");
    let link = fs::read_link(outside.join("b.txt")).unwrap();
    assert_eq!(link, Path::new("nowhere"));
    let text = fs::read_to_string(outside.join("c.txt")).unwrap();
    assert_eq!(text, "outside c.txt\n");
}

#[test]
fn an_edited_file_whose_object_is_gone_stops_the_restore_and_the_archive_stays() {
    let setup = setup(Kind::Worktree);
    make_partial(&setup);
    setup.create();
    let checkout = setup.checkout();
    fs::create_dir_all(checkout.join("outside")).unwrap();
    write(checkout.join("outside/a.txt"), "edited\n");
    let id = git(&checkout, &["hash-object", "outside/a.txt"]);
    setup.archive();
    let object = object_file(&setup, id.trim());
    let aside = object.with_extension("aside");
    fs::rename(&object, &aside).unwrap();
    take_origin_away(&setup);
    let plan = setup.restore_plan_with(false);
    let failed = setup
        .workspaces
        .restore(&setup.archives, plan, &setup.runs)
        .unwrap_err();
    assert!(
        matches!(&failed, Error::CommandFailed { operation, .. } if *operation == "checkout-index"),
        "{failed:?}"
    );
    fs::rename(&aside, &object).unwrap();
    setup.restore();
    let text = fs::read_to_string(checkout.join("outside/a.txt")).unwrap();
    assert_eq!(text, "edited\n");
}
