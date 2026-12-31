//! The tests of a removal of commits that a repository inside the checkout
//! which git does not track holds, and of a submodule that mxv cannot read.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and link the files that a person would"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::clone_tests::{FORCE, NOTHING, Setup, created, plan, removed, setup};
use super::hidden_work_tests::{EVERYTHING, WORKSPACE, texts, with_library};
use crate::git::Git;
use crate::record::WorkspaceKind;
use crate::store::Store;
use crate::testing::{git, write};
use crate::workspaces::{Allow, RemovalPlan, Workspaces};

/// Returns a setup and the checkout of its workspace [`WORKSPACE`], of `kind`.
fn with_checkout(kind: WorkspaceKind) -> (Setup, PathBuf) {
    let mut setup = setup();
    if kind == WorkspaceKind::Worktree {
        // Without mirrors, a new workspace is a worktree.
        let state = setup.fixture.dir.path().canonicalize().unwrap();
        setup.workspaces = Workspaces::new(Store::new(state.join("records")), Git);
    }
    let workspace = created(&setup, WORKSPACE);
    assert_eq!(workspace.kind, kind);
    let checkout = workspace.checkouts[0].path.clone();
    (setup, checkout)
}

/// Clones the origin of `setup` into the folder `to`, with a file of its own
/// that the origin holds too.
fn cloned(setup: &Setup, to: &Path) -> PathBuf {
    let origin = setup.fixture.origin.to_str().unwrap();
    git(
        setup.fixture.dir.path(),
        &["clone", "--quiet", origin, to.to_str().unwrap()],
    );
    to.to_path_buf()
}

/// Commits the file `book.txt` in the repository at `dir`.
fn commit(dir: &Path) {
    write(dir.join("book.txt"), "mine\n");
    git(dir, &["add", "book.txt"]);
    git(dir, &["commit", "--quiet", "-m", "Mine"]);
}

/// Returns the number of commits that the refusal of a removal with `allow`
/// counts, and the text of each that it names, without the commit.
fn refused(setup: &Setup, allow: Allow) -> (u32, Vec<String>) {
    let refused = plan(setup, WORKSPACE, allow);
    let RemovalPlan::Unpushed { commits, held, .. } = refused else {
        panic!("{refused:?}");
    };
    let held = texts(&held);
    let holders = held.iter().map(|held| {
        let (commit, holder) = held.split_once(" in ").unwrap();
        assert_eq!(commit.len(), 12, "{held}");
        holder.to_owned()
    });
    (commits, holders.collect())
}

/// Checks that no removal without the leave to delete commits deletes the one
/// that `holder` holds, and that one with every leave names it in a warning.
fn refused_until_commits_may_go(setup: &Setup, checkout: &Path, holder: &str) {
    for allow in [NOTHING, FORCE] {
        assert_eq!(refused(setup, allow), (1, vec![holder.to_owned()]));
    }
    let removal = removed(setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.checkouts[0].lost_commits(), 1);
    let [warning] = removal.warnings.try_into().unwrap();
    assert!(warning.contains(holder), "{warning}");
    assert!(!checkout.exists());
}

/// Checks that a removal with `--force` alone deletes the workspace.
fn removed_with_force(setup: &Setup, checkout: &Path) {
    let removal = removed(setup, WORKSPACE, FORCE);
    assert_eq!(removal.warnings, Vec::<String>::new());
    assert!(!checkout.exists());
}

/// Checks that a removal needs every leave because mxv cannot tell which
/// commits go, and that its warning holds `reason`. The plan alone is enough
/// for that, and the test deletes the workspace.
fn refused_as_unread(setup: &Setup, reason: &str) {
    assert_eq!(refused(setup, FORCE), (0, Vec::new()));
    let planned = plan(setup, WORKSPACE, EVERYTHING);
    let RemovalPlan::Ready(removal) = planned else {
        panic!("{planned:?}");
    };
    let [warning] = removal.warnings.try_into().unwrap();
    assert!(warning.contains(reason), "{warning}");
}

#[test]
fn a_commit_in_an_untracked_repository_needs_leave_of_its_own() {
    for kind in [WorkspaceKind::Clone, WorkspaceKind::Worktree] {
        for folder in ["library", "tools/lint"] {
            let (setup, checkout) = with_checkout(kind);
            commit(&cloned(&setup, &checkout.join(folder)));
            let holder = format!("refs/heads/main of {folder}");
            refused_until_commits_may_go(&setup, &checkout, &holder);
        }
    }
}

#[test]
fn an_untracked_repository_without_commits_of_its_own_needs_no_leave_to_delete_commits() {
    for kind in [WorkspaceKind::Clone, WorkspaceKind::Worktree] {
        let (setup, checkout) = with_checkout(kind);
        write(
            cloned(&setup, &checkout.join("library")).join("new.txt"),
            "mine\n",
        );
        // This one has no commit at all.
        git(&checkout, &["init", "--quiet", "sketch"]);
        write(checkout.join("sketch/new.txt"), "mine\n");
        let refused = plan(&setup, WORKSPACE, NOTHING);
        assert!(matches!(refused, RemovalPlan::Dirty { .. }), "{refused:?}");
        removed_with_force(&setup, &checkout);
    }
}

#[test]
fn a_worktree_that_lost_its_git_file_needs_leave_for_a_commit_in_an_untracked_repository() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Worktree);
    commit(&cloned(&setup, &checkout.join("library")));
    fs::remove_file(checkout.join(".git")).unwrap();
    let holder = "refs/heads/main of library";
    assert_eq!(refused(&setup, FORCE), (1, vec![holder.to_owned()]));
    let removal = removed(&setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.checkouts[0].lost_commits(), 1);
    assert!(!checkout.exists());
}

#[test]
fn a_submodule_that_a_change_of_branch_leaves_behind_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    git(&checkout, &["switch", "--quiet", "-c", "with-library"]);
    let library = cloned(&setup, &checkout.join("library"));
    git(&checkout, &["add", "library"]);
    git(&checkout, &["commit", "--quiet", "-m", "Add the library"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    commit(&library);
    git(&checkout, &["switch", "--quiet", "--force", WORKSPACE]);
    assert!(library.join(".git").is_dir());
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of library");
}

#[test]
fn a_submodule_left_behind_whose_git_directory_the_clone_keeps_counts_once() {
    let (setup, checkout) = with_library();
    git(
        &checkout.join("library"),
        &["switch", "--quiet", "-c", "draft"],
    );
    commit(&checkout.join("library"));
    git(
        &checkout,
        &["switch", "--quiet", "--force", "-c", "plain", "HEAD~1"],
    );
    assert!(checkout.join("library/.git").is_file());
    let holder = "refs/heads/draft of the submodule library";
    for allow in [NOTHING, FORCE] {
        assert_eq!(refused(&setup, allow), (1, vec![holder.to_owned()]));
    }
}

#[test]
fn every_commit_of_an_untracked_repository_without_a_remote_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = checkout.join("library");
    git(
        &checkout,
        &["init", "--quiet", "--initial-branch=main", "library"],
    );
    commit(&library);
    git(
        &library,
        &["commit", "--quiet", "--allow-empty", "-m", "More"],
    );
    let holder = "refs/heads/main of library".to_owned();
    assert_eq!(refused(&setup, FORCE), (2, vec![holder.clone(), holder]));
}

#[test]
fn a_commit_that_any_remote_of_an_untracked_repository_holds_does_not_count() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    let backup = setup.fixture.dir.path().join("backup.git");
    let backup = backup.to_str().unwrap();
    git(&checkout, &["init", "--quiet", "--bare", backup]);
    git(&library, &["remote", "add", "backup", backup]);
    commit(&library);
    git(&library, &["push", "--quiet", "backup", "HEAD"]);
    let planned = plan(&setup, WORKSPACE, FORCE);
    assert!(matches!(planned, RemovalPlan::Ready(_)), "{planned:?}");
    // The remote branches that a deleted remote leaves behind hold nothing.
    git(&library, &["config", "--remove-section", "remote.backup"]);
    assert_eq!(refused(&setup, FORCE).0, 1);
}

/// Returns the address of the repository at the first path, for a clone beside
/// it. The second is a folder outside the workspace.
type Address<'a> = &'a dyn Fn(&Path, &Path) -> String;

#[test]
fn a_remote_inside_the_workspace_does_not_hold_a_commit() {
    let absolute = |store: &Path, _: &Path| store.display().to_string();
    let file = |store: &Path, _: &Path| format!("file://{}", store.display());
    let host = |store: &Path, _: &Path| format!("file://localhost{}", store.display());
    let relative = |_: &Path, _: &Path| "../../store.git".to_owned();
    let linked = |store: &Path, outside: &Path| {
        let link = outside.join("link.git");
        symlink(store, &link).unwrap();
        link.display().to_string()
    };
    let addresses: [Address<'_>; 5] = [&absolute, &file, &host, &relative, &linked];
    for address in addresses {
        let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
        let store = checkout.parent().unwrap().join("store.git");
        git(
            &checkout,
            &["init", "--quiet", "--bare", store.to_str().unwrap()],
        );
        let library = cloned(&setup, &checkout.join("library"));
        let address = address(&store, setup.fixture.dir.path());
        git(&library, &["remote", "add", "store", &address]);
        commit(&library);
        git(&library, &["push", "--quiet", "store", "HEAD"]);
        assert_eq!(refused(&setup, FORCE).0, 1, "{address}");
    }
}

#[test]
fn a_bare_repository_in_the_checkout_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    git(&checkout, &["init", "--quiet", "--bare", "store.git"]);
    let library = cloned(&setup, &setup.fixture.dir.path().join("elsewhere"));
    let store = checkout.join("store.git").display().to_string();
    git(&library, &["push", "--quiet", &store, "HEAD:main"]);
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of store.git");
}

#[test]
fn a_repository_inside_a_submodule_or_another_repository_counts() {
    let (setup, checkout) = with_library();
    commit(&cloned(&setup, &checkout.join("library/inner")));
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of library/inner");

    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let outer = cloned(&setup, &checkout.join("outer"));
    commit(&outer);
    commit(&cloned(&setup, &outer.join("inner")));
    let (commits, mut held) = refused(&setup, FORCE);
    held.sort();
    assert_eq!(
        (commits, held),
        (
            2,
            vec![
                "refs/heads/main of outer".to_owned(),
                "refs/heads/main of outer/inner".to_owned()
            ]
        )
    );
}

#[test]
fn a_submodule_of_an_untracked_repository_whose_files_are_gone_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    write(library.join("new.txt"), "mine\n");
    let shelf = cloned(&setup, &library.join("shelf"));
    commit(&shelf);
    let modules = library.join(".git/modules");
    fs::create_dir_all(&modules).unwrap();
    fs::rename(shelf.join(".git"), modules.join("shelf")).unwrap();
    fs::remove_dir_all(&shelf).unwrap();
    let (commits, held) = refused(&setup, FORCE);
    assert_eq!(commits, 1);
    assert!(held[0].contains("library/.git/modules/shelf"), "{held:?}");
}

#[test]
fn an_ignored_repository_counts_except_in_a_disposable_folder() {
    for (folder, counts) in [("vendor", true), ("node_modules", false)] {
        let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
        let exclude = checkout.join(".git/info/exclude");
        write(exclude, "vendor/\nnode_modules/\n");
        commit(&cloned(&setup, &checkout.join(folder).join("library")));
        if counts {
            let holder = format!("refs/heads/main of {folder}/library");
            refused_until_commits_may_go(&setup, &checkout, &holder);
        } else {
            let refused = plan(&setup, WORKSPACE, NOTHING);
            let RemovalPlan::IgnoredFiles { paths, .. } = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(paths, ["app: node_modules/"]);
            removed_with_force(&setup, &checkout);
        }
    }
}

#[test]
fn a_repository_in_a_folder_whose_files_the_checkout_tracks_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let tools = checkout.join("tools");
    fs::create_dir(&tools).unwrap();
    write(tools.join("lint.txt"), "ours\n");
    git(&checkout, &["add", "tools"]);
    git(&checkout, &["commit", "--quiet", "-m", "Tools"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    git(&tools, &["init", "--quiet", "--initial-branch=main"]);
    git(&tools, &["add", "lint.txt"]);
    git(&tools, &["commit", "--quiet", "-m", "Mine"]);
    assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of tools");
}

#[test]
fn a_worktree_of_a_repository_that_stays_needs_no_leave() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let elsewhere = checkout.join("elsewhere");
    let add = ["worktree", "add", "--quiet", "-b", "elsewhere"];
    let add = [&add[..], &[elsewhere.to_str().unwrap()]].concat();
    git(&setup.fixture.clone, &add);
    commit(&elsewhere);
    removed_with_force(&setup, &checkout);
}

#[test]
fn a_worktree_of_the_clone_inside_the_checkout_counts_once() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    git(
        &checkout,
        &["worktree", "add", "--quiet", "-b", "inner", "inner"],
    );
    commit(&checkout.join("inner"));
    assert_eq!(
        refused(&setup, FORCE),
        (1, vec!["refs/heads/inner".to_owned()])
    );
}

#[test]
fn a_folder_that_mxv_cannot_search_needs_every_leave() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let closed = checkout.join("drafts/closed");
    fs::create_dir_all(&closed).unwrap();
    write(checkout.join("drafts/new.txt"), "mine\n");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    refused_as_unread(&setup, "drafts/closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();

    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let deep = checkout.join("drafts").join(["d"; 105].join("/"));
    fs::create_dir_all(&deep).unwrap();
    write(deep.join("new.txt"), "mine\n");
    refused_as_unread(&setup, "more than 100 folders deep");
}

#[test]
fn an_untracked_repository_that_git_cannot_read_needs_every_leave() {
    for kind in [WorkspaceKind::Clone, WorkspaceKind::Worktree] {
        let (setup, checkout) = with_checkout(kind);
        let library = cloned(&setup, &checkout.join("library"));
        commit(&library);
        fs::rename(library.join(".git/HEAD"), library.join(".git/HEAD.aside")).unwrap();
        refused_as_unread(&setup, "library");
    }
}

/// Makes a repository at `dir`, whose one commit a branch of the bare
/// repository `store` holds, with everything in `dir` in it.
fn pushed_repository(dir: &Path, store: &Path, branch: &str) {
    let parent = dir.parent().unwrap();
    git(parent, &["init", "--quiet", dir.to_str().unwrap()]);
    write(dir.join("book.txt"), "ours\n");
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "--quiet", "-m", "Library"]);
    git(dir, &["remote", "add", "origin", store.to_str().unwrap()]);
    let to = format!("HEAD:refs/heads/{branch}");
    git(dir, &["push", "--quiet", "origin", &to]);
}

/// Commits everything in `checkout` and pushes the commit.
fn all_pushed(checkout: &Path) {
    git(checkout, &["add", "--all"]);
    git(checkout, &["commit", "--quiet", "-m", "Add submodules"]);
    git(checkout, &["push", "--quiet", "origin", "HEAD"]);
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
}

/// Makes a bare repository beside the fixture's own.
fn store(setup: &Setup) -> PathBuf {
    let store = setup.fixture.dir.path().join("store.git");
    let path = store.to_str().unwrap();
    git(
        setup.fixture.dir.path(),
        &["init", "--quiet", "--bare", path],
    );
    store
}

/// The `.gitmodules` of a checkout whose submodule is in the folder `d`.
const NAMES_D: &str = "[submodule \"d\"]\n\tpath = d\n\turl = ./d\n";

#[test]
fn a_submodule_deeper_than_mxv_reads_needs_every_leave() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let store = store(&setup);
    let deepest = checkout.join(["d"; 10].join("/"));
    fs::create_dir_all(&deepest).unwrap();
    for (level, dir) in deepest.ancestors().take(10).enumerate() {
        if level > 0 {
            write(dir.join(".gitmodules"), NAMES_D);
        }
        pushed_repository(dir, &store, &format!("level-{level}"));
    }
    write(checkout.join(".gitmodules"), NAMES_D);
    all_pushed(&checkout);
    git(&checkout, &["submodule", "--quiet", "absorbgitdirs"]);
    // mxv counts the commits of each git directory below `modules` at any depth.
    let around = (0..9).fold(checkout.join(".git"), |dir, _| dir.join("modules/d"));
    let aside = around.join("aside");
    fs::rename(around.join("modules/d"), &aside).unwrap();
    write(
        deepest.join(".git"),
        format!("gitdir: {}\n", aside.display()),
    );
    let config = aside.join("config").display().to_string();
    let tree = deepest.display().to_string();
    git(
        &checkout,
        &["config", "--file", &config, "core.worktree", &tree],
    );
    refused_as_unread(&setup, "more than 8 levels deep");
    let removal = removed(&setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.warnings.len(), 1);
    assert!(!checkout.exists());
}

// The file systems of macOS hold no such name.
#[cfg(target_os = "linux")]
#[test]
fn a_submodule_whose_path_is_not_utf_8_needs_every_leave() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let store = store(&setup);
    let plain = checkout.join("caf");
    fs::create_dir(&plain).unwrap();
    pushed_repository(&plain, &store, "library");
    fs::rename(&plain, checkout.join(OsStr::from_bytes(b"caf\xff"))).unwrap();
    all_pushed(&checkout);
    refused_as_unread(&setup, "is not UTF-8");
    let removal = removed(&setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.warnings.len(), 1);
    assert!(!checkout.exists());
}

#[test]
fn a_submodule_is_named_by_its_folder_or_by_its_name_once_its_files_are_gone() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let origin = setup.fixture.origin.to_str().unwrap();
    let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    let add = ["add", "--name", "shelf-of-books", origin, "library/shelf"];
    git(&checkout, &[&local[..], &add].concat());
    all_pushed(&checkout);
    commit(&checkout.join("library/shelf"));
    let holder = |of: &str| (1, vec![format!("refs/heads/main of the submodule {of}")]);
    assert_eq!(refused(&setup, FORCE), holder("library/shelf"));
    let deinit = ["submodule", "--quiet", "deinit", "--force", "library/shelf"];
    git(&checkout, &deinit);
    assert_eq!(
        refused(&setup, FORCE),
        holder("shelf-of-books, whose files are gone")
    );
}

/// Makes the repository at `dir` a partial clone that lacks the object
/// `lacking`, such as `HEAD`, and whose remote is a program that writes the
/// file that this returns.
fn made_partial(dir: &Path, lacking: &str) -> PathBuf {
    let object = git(dir, &["rev-parse", lacking]);
    let (folder, file) = object.trim().split_at(2);
    fs::remove_file(dir.join(".git/objects").join(folder).join(file)).unwrap();
    let (marker, program) = (dir.join(".git/ran"), dir.join(".git/program"));
    write(&program, format!("#!/bin/sh\n: > '{}'\n", marker.display()));
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for (key, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", program.to_str().unwrap()),
    ] {
        git(dir, &["config", key, value]);
    }
    marker
}

#[test]
fn a_partial_clone_inside_a_checkout_is_read_without_contacting_its_remote() {
    for kind in [WorkspaceKind::Clone, WorkspaceKind::Worktree] {
        let (setup, checkout) = with_checkout(kind);
        let library = cloned(&setup, &checkout.join("library"));
        commit(&library);
        let marker = made_partial(&library, "HEAD");
        refused_as_unread(&setup, "library");
        assert!(!marker.exists(), "git contacted the remote");
    }
}

#[test]
fn a_commit_whose_contents_a_partial_clone_lacks_counts_without_contacting_its_remote() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    git(&library, &["switch", "--quiet", "--detach"]);
    commit(&library);
    let marker = made_partial(&library, "HEAD:book.txt");
    assert_eq!(
        refused(&setup, FORCE),
        (1, vec!["HEAD of library".to_owned()])
    );
    assert!(!marker.exists(), "git contacted the remote");
}

#[test]
fn a_bare_repository_counts_beside_the_repository_inside_it() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    git(&checkout, &["init", "--quiet", "--bare", "store.git"]);
    let library = cloned(&setup, &setup.fixture.dir.path().join("elsewhere"));
    let store = checkout.join("store.git");
    let address = store.display().to_string();
    git(&library, &["push", "--quiet", &address, "HEAD:main"]);
    git(&checkout, &["init", "--quiet", "inner"]);
    fs::rename(checkout.join("inner/.git"), store.join(".git")).unwrap();
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of store.git");
}

#[test]
fn a_bare_repository_whose_head_is_a_link_counts() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    git(&checkout, &["init", "--quiet", "--bare", "store.git"]);
    let library = cloned(&setup, &setup.fixture.dir.path().join("elsewhere"));
    let store = checkout.join("store.git");
    let address = store.display().to_string();
    git(&library, &["push", "--quiet", &address, "HEAD:main"]);
    fs::remove_file(store.join("HEAD")).unwrap();
    symlink("refs/heads/main", store.join("HEAD")).unwrap();
    refused_until_commits_may_go(&setup, &checkout, "refs/heads/main of store.git");
}

/// Makes the branch `other` of the repository at `dir`, with a commit that
/// shares no history with `HEAD`, and returns `HEAD` and that commit.
fn with_other_history(dir: &Path) -> [String; 2] {
    let other = git(dir, &["commit-tree", "HEAD^{tree}", "-m", "Mine"]);
    git(dir, &["branch", "other", other.trim()]);
    let head = git(dir, &["rev-parse", "HEAD"]);
    [head, other].map(|commit| commit.trim().to_owned())
}

#[test]
fn a_commit_counts_when_a_graft_or_a_replacement_joins_it_to_a_pushed_one() {
    for inside in [true, false] {
        for file in [true, false] {
            let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
            let (dir, of) = if inside {
                (cloned(&setup, &checkout.join("library")), " of library")
            } else {
                (checkout, "")
            };
            let [head, other] = with_other_history(&dir);
            if file {
                write(dir.join(".git/info/grafts"), format!("{head} {other}\n"));
            } else {
                git(&dir, &["replace", "--graft", &head, &other]);
            }
            let (_, held) = refused(&setup, FORCE);
            let named = format!("refs/heads/other{of}");
            assert!(held.contains(&named), "{held:?}");
        }
    }
}

#[test]
fn a_push_address_that_is_a_path_to_nothing_leaves_the_remote_outside_the_workspace() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    git(
        &library,
        &["remote", "set-url", "--push", "origin", "no_push"],
    );
    write(library.join("new.txt"), "mine\n");
    removed_with_force(&setup, &checkout);
}

#[test]
fn a_worktree_that_lost_its_git_file_needs_leave_for_a_commit_in_its_submodule() {
    for gone in [false, true] {
        let (setup, checkout) = with_checkout(WorkspaceKind::Worktree);
        let origin = setup.fixture.origin.to_str().unwrap();
        let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
        let add = ["add", "--name", "shelf-of-books", origin, "library/shelf"];
        git(&checkout, &[&local[..], &add].concat());
        all_pushed(&checkout);
        commit(&checkout.join("library/shelf"));
        fs::remove_file(checkout.join(".git")).unwrap();
        let of = if gone {
            fs::remove_dir_all(checkout.join("library/shelf")).unwrap();
            "shelf-of-books, whose files are gone"
        } else {
            "library/shelf"
        };
        let holder = format!("refs/heads/main of the submodule {of}");
        assert_eq!(refused(&setup, FORCE), (1, vec![holder.clone()]));
        let removal = removed(&setup, WORKSPACE, EVERYTHING);
        assert_eq!(removal.checkouts[0].lost_commits(), 1);
        let named = |warning: &String| warning.contains(&holder);
        assert!(removal.warnings.iter().any(named), "{removal:?}");
        assert!(!checkout.exists());
    }
}

#[test]
fn the_patches_of_a_repository_inside_a_checkout_name_a_submodule_by_its_commit_alone() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    let shelf = library.join(".git/shelf");
    git(&library, &["init", "--quiet", ".git/shelf"]);
    let (marker, program) = (library.join(".git/ran"), library.join(".git/program"));
    let script = format!("#!/bin/sh\n: > '{}'\n", marker.display());
    write(&program, script);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &shelf,
        &["config", "diff.external", program.to_str().unwrap()],
    );
    git(&library, &["config", "diff.submodule", "diff"]);
    git(&library, &["switch", "--quiet", "--detach"]);
    for text in ["one\n", "two\n"] {
        write(shelf.join("book.txt"), text);
        git(&shelf, &["add", "book.txt"]);
        git(&shelf, &["commit", "--quiet", "-m", "Book"]);
        let commit = git(&shelf, &["rev-parse", "HEAD"]);
        let entry = format!("160000,{},shelf", commit.trim());
        git(&library, &["update-index", "--add", "--cacheinfo", &entry]);
        git(&library, &["commit", "--quiet", "-m", "Shelf"]);
    }
    git(&library, &["switch", "--quiet", "main"]);
    let holder = "the reflog of HEAD of library".to_owned();
    assert_eq!(refused(&setup, FORCE), (2, vec![holder.clone(), holder]));
    assert!(!marker.exists(), "git read the files of the submodule");
}

#[test]
fn a_push_address_with_a_slash_that_names_nothing_holds_no_commit() {
    for gone in [false, true] {
        let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
        let library = cloned(&setup, &checkout.join("library"));
        write(library.join("new.txt"), "mine\n");
        let shelf = cloned(&setup, &library.join("shelf"));
        let store = checkout.parent().unwrap().join("store.git");
        let address = store.to_str().unwrap();
        git(&checkout, &["init", "--quiet", "--bare", address]);
        let push = ["remote", "set-url", "--push", "origin"];
        git(&shelf, &[&push[..], &["../../../store.git"]].concat());
        commit(&shelf);
        git(&shelf, &["push", "--quiet", "origin", "HEAD"]);
        if gone {
            // From the git directory, the address names nothing.
            let modules = library.join(".git/modules");
            fs::create_dir_all(&modules).unwrap();
            fs::rename(shelf.join(".git"), modules.join("shelf")).unwrap();
            fs::remove_dir_all(&shelf).unwrap();
        } else {
            fs::remove_dir_all(&store).unwrap();
        }
        // The commit that the clone began with counts too.
        assert_eq!(refused(&setup, FORCE).0, 2, "{gone}");
    }
}

/// Writes a program into the git directory of the repository at `dir`, which
/// makes a file and then runs `then`, and returns the file and the program.
fn with_program(dir: &Path, then: &str) -> (PathBuf, String) {
    let (marker, program) = (dir.join(".git/ran"), dir.join(".git/program"));
    let script = format!("#!/bin/sh\n: > '{}'\n{then}", marker.display());
    write(&program, script);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    (marker, program.to_str().unwrap().to_owned())
}

#[test]
fn a_signed_commit_of_a_repository_inside_a_checkout_counts_without_a_check_of_its_signature() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    // It reads the whole commit, because git fails when it cannot write it all.
    let signs = "cat > /dev/null\n\
                 echo '[GNUPG:] SIG_CREATED ' >&2\n\
                 echo '-----BEGIN PGP SIGNATURE-----'\n\
                 echo '-----END PGP SIGNATURE-----'\n";
    let (marker, program) = with_program(&library, signs);
    for (key, value) in [
        ("gpg.program", program.as_str()),
        ("commit.gpgSign", "true"),
        ("log.showSignature", "true"),
    ] {
        git(&library, &["config", key, value]);
    }
    commit(&library);
    fs::remove_file(&marker).unwrap();
    assert_eq!(
        refused(&setup, FORCE),
        (1, vec!["refs/heads/main of library".to_owned()])
    );
    assert!(!marker.exists(), "git checked the signature");
    // The setting makes git check it.
    git(&library, &["log", "-1"]);
    assert!(marker.exists());
}

#[test]
fn the_patches_of_a_repository_inside_a_checkout_hold_its_files_as_they_are() {
    let (setup, checkout) = with_checkout(WorkspaceKind::Clone);
    let library = cloned(&setup, &checkout.join("library"));
    let (marker, program) = with_program(&library, "cat \"$1\"\n");
    git(&library, &["config", "diff.book.textconv", &program]);
    fs::create_dir_all(library.join(".git/info")).unwrap();
    write(library.join(".git/info/attributes"), "*.txt diff=book\n");
    git(&library, &["switch", "--quiet", "--detach"]);
    commit(&library);
    assert_eq!(
        refused(&setup, FORCE),
        (1, vec!["HEAD of library".to_owned()])
    );
    assert!(!marker.exists(), "git converted a file");
    // The setting makes git convert it.
    git(&library, &["log", "-p", "-1"]);
    assert!(marker.exists());
}
