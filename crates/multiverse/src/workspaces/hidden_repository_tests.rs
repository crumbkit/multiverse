//! The tests of a removal of work that a repository inside the checkout, or
//! a reference or worktree of the checkout's own repository, holds.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and git write"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use super::clone_tests::{FORCE, NOTHING, Setup, created, plan, removed, setup};
use super::hidden_work_tests::{
    EVERYTHING, WORKSPACE, refusal, refusal_of_hidden, removed_plan_is_ready, removed_with_force,
    stash_in, texts, with_library,
};
use crate::backend::{Backend as _, Unread};
use crate::disposable::PathGlob;
use crate::git::{Git, with_env};
use crate::record::WorkspaceKind;
use crate::store::Store;
use crate::testing::{git, named_pipe, open_pull_request, push_branch, silent_monitor, write};
use crate::workspaces::{Allow, Mode, RemovalPlan, Workspaces};

/// Commits on the branch `draft` of the repository at `dir`, and checks out
/// again what was checked out before.
fn commit_on_draft(dir: &Path) {
    git(dir, &["checkout", "--quiet", "-b", "draft"]);
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "Mine"]);
    git(dir, &["checkout", "--quiet", "-"]);
}

/// Makes a commit in the repository at `dir` that only `reference` holds.
fn commit_under(dir: &Path, reference: &str) -> String {
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Mine"];
    let commit = git(dir, &commit).trim().to_owned();
    git(dir, &["update-ref", reference, &commit]);
    commit
}

/// Returns the commits, the linked worktrees and the unread submodule that the
/// refusal of a removal with `allow` names.
fn unpushed_refusal(setup: &Setup, allow: Allow) -> (u32, Vec<String>, bool) {
    let refused = plan(setup, WORKSPACE, allow);
    let RemovalPlan::Unpushed {
        commits,
        worktrees,
        unread,
        ..
    } = refused
    else {
        panic!("{refused:?}");
    };
    (commits, worktrees, unread == [Unread::Submodule])
}

/// Checks that a removal with `--force` alone is refused, because git cannot
/// read a submodule.
fn refused_unread(setup: &Setup) {
    assert_eq!(unpushed_refusal(setup, FORCE), (0, Vec::new(), true));
}

/// Returns how many commits the refusal of a removal with `allow` counts.
fn unpushed(setup: &Setup, allow: Allow) -> u32 {
    unpushed_refusal(setup, allow).0
}

/// Returns what holds each commit that the refusal of a removal with `allow`
/// names, without the commit.
fn holders(setup: &Setup, allow: Allow) -> Vec<String> {
    let refused = plan(setup, WORKSPACE, allow);
    let RemovalPlan::Unpushed { commits, held, .. } = refused else {
        panic!("{refused:?}");
    };
    let held = texts(&held);
    assert_eq!(usize::try_from(commits).unwrap(), held.len(), "{held:?}");
    held.iter()
        .map(|held| {
            let (commit, holder) = held.split_once(" in ").unwrap();
            assert_eq!(commit.len(), 12, "{held}");
            holder.to_owned()
        })
        .collect()
}

/// Checks that no removal of the workspace at `checkout` deletes its commit,
/// which `holder` holds, without the leave to delete commits, and that one with
/// every leave names the commit in a warning.
fn refused_until_commits_may_go(setup: &Setup, checkout: &Path, holder: &str) {
    for allow in [NOTHING, FORCE] {
        assert_eq!(holders(setup, allow), [holder], "{allow:?}");
    }
    assert!(checkout.exists());
    let removal = removed(setup, WORKSPACE, EVERYTHING);
    let [warning] = removal.warnings.try_into().unwrap();
    assert!(warning.contains(holder), "{warning}");
    assert!(!checkout.exists());
}

/// Moves the git directory of the submodule `library` to `to`, a path
/// relative to the checkout, and keeps it and the submodule `shelf` working.
fn move_library(checkout: &Path, to: &str) {
    let to = checkout.join(to);
    fs::rename(checkout.join(".git/modules/library"), &to).unwrap();
    for (folder, dir) in [
        ("library", to.clone()),
        ("library/shelf", to.join("modules/shelf")),
    ] {
        let config = dir.join("config").display().to_string();
        let tree = checkout.join(folder).display().to_string();
        let set = ["config", "--file", &config, "core.worktree", &tree];
        git(checkout, &set);
        let link = format!("gitdir: {}\n", dir.display());
        write(checkout.join(folder).join(".git"), link);
    }
}

#[test]
fn a_forced_removal_with_an_unreadable_submodule_also_needs_leave_to_delete_commits() {
    let (setup, checkout) = with_library();
    commit_on_draft(&checkout.join("library"));
    let modules = checkout.join(".git/modules/library");
    fs::rename(modules.join("HEAD"), modules.join("HEAD.aside")).unwrap();
    refused_unread(&setup);
    let removal = removed(&setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.warnings.len(), 1, "{:?}", removal.warnings);
    assert!(!checkout.exists());
}

#[test]
fn a_forced_removal_with_an_unreadable_git_directory_in_a_submodule_needs_leave_too() {
    for place in ["library/.git", ".git/side"] {
        let (setup, checkout) = with_library();
        if place == "library/.git" {
            fs::remove_file(checkout.join(place)).unwrap();
            fs::rename(checkout.join(".git/modules/library"), checkout.join(place)).unwrap();
        } else {
            move_library(&checkout, place);
        }
        fs::remove_file(checkout.join(place).join("HEAD")).unwrap();
        if place == "library/.git" {
            let refused = plan(&setup, WORKSPACE, FORCE);
            let RemovalPlan::Unpushed { unread, .. } = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(unread[0], Unread::SubmoduleDamaged("library".to_owned()));
        } else {
            refused_unread(&setup);
        }
        removed(&setup, WORKSPACE, EVERYTHING);
        assert!(!checkout.exists());
    }
}

#[test]
fn a_marked_path_that_is_no_regular_file_refuses_the_removal_and_is_not_read() {
    let (setup, checkout) = with_library();
    let file = checkout.join("local.txt");
    let same = checkout.join(".git/same.txt");
    write(&same, "committed\n");
    git(&checkout, &["update-index", "--skip-worktree", "local.txt"]);
    let trace = setup.fixture.dir.path().join("trace");
    let shown = trace.display().to_string();
    let targets = [None, Some(same.as_path()), Some(Path::new("/dev/zero"))];
    for target in targets {
        fs::remove_file(&file).unwrap();
        match target {
            Some(target) => symlink(target, &file).unwrap(),
            None => named_pipe(&file),
        }
        // With the pipe or the device, a git that reads the path never ends.
        let named = with_env(&[("GIT_TRACE2_EVENT", &shown)], || refusal(&setup));
        assert_eq!(
            named,
            ["app: the file local.txt is marked skip-worktree and has local edits"]
        );
    }
    let trace = fs::read_to_string(&trace).unwrap();
    assert!(!trace.contains("hash-object"), "{trace}");
}

#[test]
fn a_plan_writes_no_reference_into_a_repository_outside_the_checkout() {
    let (setup, checkout) = with_library();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    git(
        &root,
        &["clone", "--quiet", "--shared", "library.git", "out"],
    );
    let out = root.join("out");
    git(&out, &["update-ref", "refs/mxv/origin/heads/other", "HEAD"]);
    let before = git(&out, &["for-each-ref"]);
    fs::remove_file(checkout.join("library/.git")).unwrap();
    symlink(out.join(".git"), checkout.join("library/.git")).unwrap();
    let _ = setup
        .workspaces
        .plan_removal(&WORKSPACE.parse().unwrap(), NOTHING);
    assert_eq!(git(&out, &["for-each-ref"]), before);
}

#[test]
fn a_symbolic_link_in_place_of_a_submodule_is_not_entered() {
    let (setup, checkout) = with_library();
    let shelf = checkout.join("library/shelf");
    fs::remove_dir_all(&shelf).unwrap();
    symlink("..", &shelf).unwrap();
    // git's own status fails on such a link, unless the index marks it.
    let mark = ["update-index", "--assume-unchanged", "shelf"];
    git(&checkout.join("library"), &mark);
    let found = Git.concealed(&checkout, &setup.workspaces.host).unwrap();
    let entered: Vec<&str> = found
        .submodules
        .iter()
        .map(|work| work.path.as_str())
        .collect();
    assert_eq!(entered, ["library"]);
    assert_eq!(found.unlisted, ["library/shelf"]);
    assert!(!refusal(&setup).is_empty());
}

#[test]
fn a_file_in_place_of_a_directory_of_marked_files_refuses_the_removal() {
    let (setup, checkout) = with_library();
    fs::create_dir(checkout.join("dir")).unwrap();
    write(checkout.join("dir/x"), "committed\n");
    git(&checkout, &["add", "dir/x"]);
    git(&checkout, &["commit", "--quiet", "-m", "Add dir"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    git(&checkout, &["update-index", "--skip-worktree", "dir/x"]);
    fs::remove_dir_all(checkout.join("dir")).unwrap();
    write(checkout.join("dir"), "mine\n");
    assert_eq!(refusal(&setup), ["app: ?? dir"]);
}

#[test]
fn a_socket_or_a_named_pipe_does_not_stop_the_removal() {
    let (setup, checkout) = with_library();
    // The path of a socket has a short limit, so it is bound elsewhere.
    let short = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let _socket = UnixListener::bind(short.path().join("s")).unwrap();
    fs::rename(short.path().join("s"), checkout.join("dev.sock")).unwrap();
    named_pipe(&checkout.join("library/pipe"));
    removed_plan_is_ready(&setup);
}

#[test]
fn the_disposable_paths_of_a_checkout_are_read_beside_an_unreadable_submodule() {
    let (setup, checkout) = with_library();
    write(checkout.join(".git/info/exclude"), "node_modules/\n");
    let person = &setup.fixture.clone;
    write(person.join(".git/info/exclude"), "node_modules/\n");
    for dir in [&checkout, person] {
        fs::create_dir(dir.join("node_modules")).unwrap();
        write(dir.join("node_modules/a.js"), "built\n");
        write(dir.join("library/.git"), "gitdir: ../.git/modules/gone\n");
    }
    let name = WORKSPACE.parse().unwrap();
    let workspace = setup.workspaces.find(&name).unwrap().unwrap();
    let usage = setup.workspaces.disk_usage(&workspace).unwrap();
    assert_eq!(usage.disposable.len(), 1);
    let globs = [PathGlob::parse("node_modules/").unwrap()];
    fs::remove_dir_all(checkout.join("node_modules")).unwrap();
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs, Mode::DryRun)
        .unwrap();
    assert_eq!(cloned.paths, ["app: node_modules/"]);
}

#[test]
fn a_commit_that_only_another_reference_holds_refuses_the_removal() {
    let (setup, checkout) = with_library();
    commit_under(&checkout, "refs/backup/x");
    assert_eq!(holders(&setup, NOTHING), ["refs/backup/x"]);
    assert_eq!(holders(&setup, FORCE), ["refs/backup/x"]);
    removed(&setup, WORKSPACE, EVERYTHING);
    assert!(!checkout.exists());
}

/// Adds a linked worktree with a detached `HEAD` to the repository at
/// `checkout`, and returns its directory.
fn linked_worktree(setup: &Setup, checkout: &Path) -> PathBuf {
    let linked = setup.fixture.dir.path().canonicalize().unwrap();
    let linked = linked.join("linked");
    let shown = linked.display().to_string();
    let add = ["worktree", "add", "--quiet", "--detach", &shown];
    git(checkout, &add);
    linked
}

#[test]
fn a_commit_that_only_a_linked_worktree_holds_refuses_the_removal_and_names_it() {
    let (setup, checkout) = with_library();
    let linked = linked_worktree(&setup, &checkout);
    commit_under(&linked, "HEAD");
    assert_eq!(
        unpushed_refusal(&setup, NOTHING),
        (1, vec![linked.display().to_string()], false)
    );
    assert_eq!(holders(&setup, NOTHING), ["worktrees/linked/HEAD"]);
}

#[test]
fn a_linked_worktree_that_holds_no_unpushed_commit_is_not_named_beside_one() {
    let (setup, checkout) = with_library();
    linked_worktree(&setup, &checkout);
    commit_under(&checkout, "refs/backup/x");
    assert_eq!(unpushed_refusal(&setup, NOTHING), (1, Vec::new(), false));
}

#[test]
fn a_linked_worktree_whose_directory_is_gone_is_in_no_warning_and_its_commit_counts() {
    let (setup, checkout) = with_library();
    let linked = linked_worktree(&setup, &checkout);
    let aside = linked.with_extension("aside");
    fs::rename(&linked, &aside).unwrap();
    let planned = plan(&setup, WORKSPACE, NOTHING);
    let RemovalPlan::Ready(removal) = planned else {
        panic!("{planned:?}");
    };
    assert!(removal.warnings.is_empty(), "{:?}", removal.warnings);
    fs::rename(&aside, &linked).unwrap();
    commit_under(&linked, "HEAD");
    fs::remove_dir_all(&linked).unwrap();
    assert_eq!(unpushed_refusal(&setup, NOTHING), (1, Vec::new(), false));
}

#[test]
fn a_commit_of_a_detached_head_that_was_left_is_named_by_the_reflog() {
    let (setup, checkout) = with_library();
    git(&checkout, &["checkout", "--quiet", "--detach"]);
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Mine"],
    );
    git(&checkout, &["checkout", "--quiet", WORKSPACE]);
    assert_eq!(holders(&setup, NOTHING), ["the reflog of HEAD"]);
}

#[test]
fn a_linked_worktree_without_a_commit_of_its_own_is_named_in_a_warning() {
    let (setup, checkout) = with_library();
    let linked = linked_worktree(&setup, &checkout);
    let removal = removed(&setup, WORKSPACE, NOTHING);
    let [warning] = removal.warnings.try_into().unwrap();
    assert!(warning.contains(linked.to_str().unwrap()), "{warning}");
}

#[test]
fn the_references_of_an_ordinary_clone_do_not_stop_the_removal() {
    let setup = setup();
    // A commit that origin holds only as the head of a pull request.
    let pull = push_branch(&setup.fixture, "proposal");
    open_pull_request(&setup.fixture, 5, &pull);
    let origin = &setup.fixture.origin;
    git(origin, &["update-ref", "-d", "refs/heads/proposal"]);
    git(origin, &["tag", "v1", "main"]);
    let checkout = created(&setup, WORKSPACE).checkouts[0].path.clone();
    let fork = setup.fixture.dir.path().join("fork");
    let fork = fork.display().to_string();
    git(
        setup.fixture.dir.path(),
        &[
            "clone",
            "--quiet",
            "--bare",
            origin.to_str().unwrap(),
            &fork,
        ],
    );
    let extra = ["commit-tree", "HEAD^{tree}", "-m", "On the fork"];
    let extra = git(Path::new(&fork), &extra).trim().to_owned();
    git(
        Path::new(&fork),
        &["update-ref", "refs/heads/theirs", &extra],
    );
    git(&checkout, &["remote", "add", "fork", &fork]);
    git(&checkout, &["fetch", "--quiet", "--tags", "--all"]);
    git(
        &checkout,
        &[
            "fetch",
            "--quiet",
            "origin",
            "refs/pull/5/head:refs/pull/5/head",
        ],
    );
    git(
        &checkout,
        &[
            "fetch",
            "--quiet",
            "origin",
            "+refs/pull/*/head:refs/remotes/origin/pr/*",
        ],
    );
    git(&checkout, &["update-ref", "refs/prefetch/x", &extra]);
    git(
        &checkout,
        &["update-ref", "refs/mxv/origin/heads/x", &extra],
    );
    git(&checkout, &["update-ref", "refs/backup/pushed", "HEAD"]);
    git(&checkout, &["tag", "own", "HEAD"]);
    removed_plan_is_ready(&setup);
}

/// Gives the submodule `library` a git directory inside its own folder.
pub(super) fn with_own_git_directory(checkout: &Path) -> PathBuf {
    let library = checkout.join("library");
    fs::remove_file(library.join(".git")).unwrap();
    fs::rename(checkout.join(".git/modules/library"), library.join(".git")).unwrap();
    let config = library.join(".git/config").display().to_string();
    git(
        checkout,
        &["config", "--file", &config, "--unset", "core.worktree"],
    );
    write(
        library.join("shelf/.git"),
        "gitdir: ../.git/modules/shelf\n",
    );
    let config = library.join(".git/modules/shelf/config");
    let config = config.display().to_string();
    git(
        checkout,
        &[
            "config",
            "--file",
            &config,
            "core.worktree",
            "../../../shelf",
        ],
    );
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
    library
}

/// Checks that a removal with `--force` alone is refused for no commit, because
/// the submodule `library` keeps its git directory in its own folder.
fn refused_as_own(setup: &Setup) {
    let refused = plan(setup, WORKSPACE, FORCE);
    let RemovalPlan::Unpushed {
        commits: 0, unread, ..
    } = refused
    else {
        panic!("{refused:?}");
    };
    let own = Unread::SubmoduleOwnGitDir("library".to_owned());
    assert_eq!(unread, [own]);
}

#[test]
fn a_repository_below_a_submodule_with_its_own_git_directory_refuses_the_removal() {
    let deinit = ["submodule", "--quiet", "deinit", "--force", "shelf"];
    let name = "library/.git/modules/shelf";

    let (setup, checkout) = with_library();
    let library = with_own_git_directory(&checkout);
    refused_as_own(&setup);
    stash_in(&library.join("shelf"));
    git(&library, &deinit);
    // mxv reads no stash entry of a repository below such a submodule.
    refused_as_own(&setup);

    let (setup, checkout) = with_library();
    let library = with_own_git_directory(&checkout);
    commit_on_draft(&library.join("shelf"));
    git(&library, &deinit);
    let holder = format!("refs/heads/draft of {name}, whose files are gone");
    assert_eq!(holders(&setup, FORCE), [holder]);
    removed(&setup, WORKSPACE, EVERYTHING);
    assert!(!checkout.exists());
}

#[test]
fn a_commit_in_a_submodule_whose_git_directory_is_anywhere_refuses_the_removal() {
    let side = |checkout: &Path| move_library(checkout, ".git/side");
    let link = |checkout: &Path| {
        move_library(checkout, ".git/side");
        symlink("../side", checkout.join(".git/modules/library")).unwrap();
        write(
            checkout.join("library/.git"),
            "gitdir: ../.git/modules/library\n",
        );
    };
    let places: [&dyn Fn(&Path); 2] = [&side, &link];
    for place in places {
        for reference in ["refs/heads/draft", "refs/backup/x"] {
            let (setup, checkout) = with_library();
            place(&checkout);
            removed_plan_is_ready(&setup);
            commit_under(&checkout.join("library"), reference);
            let holder = format!("{reference} of the submodule library");
            refused_until_commits_may_go(&setup, &checkout, &holder);
        }
    }
    for reference in ["refs/heads/draft", "refs/backup/x"] {
        let (setup, checkout) = with_library();
        commit_under(&with_own_git_directory(&checkout), reference);
        assert_eq!(holders(&setup, FORCE), [format!("{reference} of library")]);
        let removal = removed(&setup, WORKSPACE, EVERYTHING);
        assert_eq!(removal.warnings.len(), 2, "{:?}", removal.warnings);
        assert!(!checkout.exists());
    }
}

#[test]
fn a_commit_that_only_another_reference_of_a_submodule_holds_refuses_the_removal() {
    let (setup, checkout) = with_library();
    commit_under(&checkout.join("library"), "refs/backup/x");
    assert_eq!(unpushed(&setup, NOTHING), 1);
    assert_eq!(
        holders(&setup, FORCE),
        ["refs/backup/x of the submodule library"]
    );
}

#[test]
fn a_pull_request_that_a_submodule_fetched_under_its_own_name_adds_no_commit() {
    for own in [false, true] {
        let (setup, checkout) = with_library();
        if own {
            with_own_git_directory(&checkout);
        }
        for reference in ["refs/pull/5/head", "refs/merge-requests/5/head"] {
            commit_under(&checkout.join("library"), reference);
        }
        if own {
            refused_as_own(&setup);
        } else {
            removed_plan_is_ready(&setup);
        }
    }
}

#[test]
fn a_commit_in_a_submodule_of_a_worktree_needs_leave_of_its_own() {
    let mut setup = with_library().0;
    // Without mirrors, a new workspace is a worktree.
    let state = setup.fixture.dir.path().canonicalize().unwrap();
    setup.workspaces = Workspaces::new(Store::new(state.join("records")), Git);
    let name = "in-a-worktree";
    let workspace = created(&setup, name);
    assert_eq!(workspace.kind, WorkspaceKind::Worktree);
    let checkout = workspace.checkouts[0].path.clone();
    let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    let update = ["update", "--init", "--recursive"];
    git(&checkout, &[&local[..], &update].concat());
    assert!(matches!(plan(&setup, name, NOTHING), RemovalPlan::Ready(_)));
    commit_on_draft(&checkout.join("library"));
    for allow in [NOTHING, FORCE] {
        let refused = plan(&setup, name, allow);
        let RemovalPlan::Unpushed { commits, held, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(commits, 1);
        let holder = " in refs/heads/draft of the submodule library";
        assert!(texts(&held)[0].ends_with(holder), "{held:?}");
    }
    let removal = removed(&setup, name, EVERYTHING);
    assert_eq!(removal.checkouts[0].lost_commits(), 1);
    assert!(!checkout.exists());
}

#[test]
fn another_commit_of_a_submodule_that_the_index_marks_refuses_the_removal() {
    for flag in ["skip-worktree", "assume-unchanged"] {
        let (setup, checkout) = with_library();
        git(
            &checkout,
            &["update-index", &format!("--{flag}"), "library"],
        );
        removed_plan_is_ready(&setup);
        let library = checkout.join("library");
        git(&library, &["commit", "--quiet", "--allow-empty", "-m", "2"]);
        git(
            &library,
            &["push", "--quiet", "origin", "HEAD:refs/heads/2"],
        );
        assert_eq!(
            refusal_of_hidden(&setup, &checkout),
            [format!(
                "app: the submodule library is marked {flag} and has another commit checked out than the index names"
            )]
        );
        removed_with_force(&setup, &checkout);
    }
}

#[test]
fn a_stash_that_git_cannot_read_stops_the_removal() {
    for broken in ["mode", "content"] {
        let (setup, checkout) = with_library();
        stash_in(&checkout.join("library"));
        let stash = checkout.join(".git/modules/library/refs/stash");
        if broken == "mode" {
            fs::set_permissions(&stash, fs::Permissions::from_mode(0o000)).unwrap();
        } else {
            write(&stash, "broken\n");
        }
        let planned = setup
            .workspaces
            .plan_removal(&WORKSPACE.parse().unwrap(), NOTHING);
        assert!(planned.is_err(), "{broken}: {planned:?}");
        assert!(Git.stash_entries(&checkout.join("library")).is_err());
    }
}

#[test]
fn a_stash_without_a_reflog_counts() {
    let (setup, checkout) = with_library();
    let library = checkout.join("library");
    stash_in(&library);
    let stash = git(&library, &["rev-parse", "refs/stash"]);
    fs::remove_file(checkout.join(".git/modules/library/logs/refs/stash")).unwrap();
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: the submodule library holds 1 stash entry"]
    );
    let entries = Git.stash_entries(&library).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].commit, stash.trim());
}

#[test]
fn an_edit_that_a_file_system_monitor_does_not_report_refuses_the_removal() {
    for (folder, file) in [("", "local.txt"), ("library/", "book.txt")] {
        let (setup, checkout) = with_library();
        let dir = checkout.join(folder);
        silent_monitor(&dir, setup.fixture.dir.path());
        write(dir.join(file), "edited\n");
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
        let named = refusal(&setup);
        let shown = format!("{folder}{file}");
        assert!(
            named.iter().any(|item| item.ends_with(&shown)),
            "{shown}: {named:?}"
        );
    }
}

#[test]
fn a_file_that_the_status_shows_comes_after_the_work_that_it_does_not_show() {
    let (setup, checkout) = with_library();
    write(checkout.join("notes.txt"), "mine\n");
    stash_in(&checkout.join("library"));
    assert_eq!(
        refusal(&setup),
        [
            "app: the submodule library holds 1 stash entry",
            "app: ?? notes.txt"
        ]
    );
}

#[test]
fn a_stash_entry_of_any_submodule_comes_before_the_changes_of_each() {
    let (setup, checkout) = with_library();
    for number in 0..12 {
        write(checkout.join(format!("library/{number}.txt")), "mine\n");
    }
    stash_in(&checkout.join("library/shelf"));
    let named = refusal(&setup);
    assert_eq!(
        named[0],
        "app: the submodule library/shelf holds 1 stash entry"
    );
    assert!(named.len() > 12, "{named:?}");
}

#[test]
fn a_repository_part_that_the_caller_names_reaches_no_command() {
    let (setup, _) = with_library();
    for (name, value) in [
        ("GIT_ATTR_SOURCE", "no-such-tree"),
        ("GIT_REFERENCE_BACKEND", "no-such-format"),
    ] {
        with_env(&[(name, value)], || removed_plan_is_ready(&setup));
    }
}

#[test]
fn a_trace_that_the_caller_asks_for_stops_no_removal_and_hides_no_stash() {
    let (setup, checkout) = with_library();
    let library = checkout.join("library");
    with_env(&[("GIT_TRACE", "1")], || {
        removed_plan_is_ready(&setup);
        assert!(Git.stash_entries(&library).unwrap().is_empty());
        stash_in(&library);
        assert_eq!(Git.stash_entries(&library).unwrap().len(), 1);
    });
}
