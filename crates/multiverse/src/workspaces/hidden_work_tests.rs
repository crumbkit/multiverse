//! The tests of a removal of work that `git status` in the top checkout
//! does not show.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::clone_tests::{FORCE, NOTHING, Setup, created, plan, removed, setup};
use crate::backend::{Backend as _, HeldCommits, Unread};
use crate::disposable::PathGlob;
use crate::error::Error;
use crate::git::{Git, with_env};
use crate::record::WorkspaceKind;
use crate::store::Store;
use crate::testing::{git, write};
use crate::workspaces::{Allow, RemovalOutcome, RemovalPlan, Workspaces};

pub(super) const WORKSPACE: &str = "reading-list";

/// The leave to discard changes and to delete commits that no origin holds.
pub(super) const EVERYTHING: Allow = Allow {
    discard_changes: true,
    delete_unmerged: true,
};

/// The options that let git clone a submodule from a local directory.
const LOCAL: [&str; 3] = ["-c", "protocol.file.allow=always", "submodule"];

/// Returns the text of each commit of `held`.
pub(super) fn texts(held: &[HeldCommits]) -> Vec<String> {
    held.iter().flat_map(HeldCommits::texts).collect()
}

/// Makes the origin `<name>.git` with one commit of the file `book.txt`, and
/// with `inner` as its submodule when given, and returns the origin.
fn origin(root: &Path, name: &str, inner: Option<(&str, &Path)>) -> PathBuf {
    let bare = format!("{name}.git");
    let work = root.join(name);
    git(root, &["init", "--quiet", "--bare", &bare]);
    git(root, &["clone", "--quiet", &bare, name]);
    write(work.join("book.txt"), "committed\n");
    git(&work, &["add", "book.txt"]);
    if let Some((folder, url)) = inner {
        let add = ["--quiet", "add", url.to_str().unwrap(), folder];
        git(&work, &[&LOCAL[..], &add].concat());
    }
    git(&work, &["commit", "--quiet", "-m", "Library"]);
    git(&work, &["push", "--quiet", "origin", "HEAD"]);
    root.join(bare)
}

/// Returns a setup and the checkout of its workspace [`WORKSPACE`], whose
/// submodule `library` holds the submodule `shelf`. No origin lacks a
/// commit, and nothing is changed.
pub(super) fn with_library() -> (Setup, PathBuf) {
    let setup = setup();
    let root = setup.fixture.dir.path().canonicalize().unwrap();
    let shelf = origin(&root, "shelf", None);
    let library = origin(&root, "library", Some(("shelf", &shelf)));
    let person = &setup.fixture.clone;
    let add = ["--quiet", "add", library.to_str().unwrap(), "library"];
    git(person, &[&LOCAL[..], &add].concat());
    write(person.join("local.txt"), "committed\n");
    git(person, &["add", "local.txt"]);
    git(person, &["commit", "--quiet", "-m", "Add the library"]);
    git(person, &["push", "--quiet", "origin", "main"]);
    let workspace = created(&setup, WORKSPACE);
    let checkout = workspace.checkouts[0].path.clone();
    let update = ["--quiet", "update", "--init", "--recursive"];
    git(&checkout, &[&LOCAL[..], &update].concat());
    assert!(checkout.join("library/shelf/book.txt").is_file());
    (setup, checkout)
}

/// Returns what the refusal of a removal without `--force` names, and
/// checks that git's own status in `checkout` shows nothing.
pub(super) fn refusal_of_hidden(setup: &Setup, checkout: &Path) -> Vec<String> {
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
    refusal(setup)
}

/// Returns what the refusal of a removal without `--force` names.
pub(super) fn refusal(setup: &Setup) -> Vec<String> {
    match plan(setup, WORKSPACE, NOTHING) {
        RemovalPlan::Dirty { changes, .. } => changes,
        RemovalPlan::IgnoredFiles { paths, .. } => paths,
        other @ (RemovalPlan::NotFound
        | RemovalPlan::StrayCommits { .. }
        | RemovalPlan::Unpushed { .. }
        | RemovalPlan::Stashed { .. }
        | RemovalPlan::Locked { .. }
        | RemovalPlan::Unowned { .. }
        | RemovalPlan::Ready(_)) => panic!("{other:?}"),
    }
}

/// Checks that `--force` still removes the workspace at `checkout`.
pub(super) fn removed_with_force(setup: &Setup, checkout: &Path) {
    removed(setup, WORKSPACE, FORCE);
    assert!(!checkout.exists());
}

/// Returns the settings that each hide what the submodule named `name` holds
/// from the status of the checkout around it, with the git command that writes
/// each.
fn hiding_settings(name: &str) -> Vec<(&'static str, Vec<String>)> {
    let ignore = format!("submodule.{name}.ignore");
    let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    vec![
        (
            "diff.ignoreSubmodules",
            words(&["config", "diff.ignoreSubmodules", "all"]),
        ),
        (".git/config", words(&["config", &ignore, "all"])),
        (
            ".gitmodules",
            words(&["config", "--file", ".gitmodules", &ignore, "all"]),
        ),
    ]
}

fn a_hidden_submodule_path_refuses(parent: &str, submodule: &str, name: &str, file: &str) {
    for (setting, words) in hiding_settings(name) {
        let (setup, checkout) = with_library();
        let parent = checkout.join(parent);
        git(
            &parent,
            &words.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        write(checkout.join(submodule).join(file), "mine\n");
        let named = refusal(&setup);
        let path = format!("{submodule}/{file}");
        assert!(
            named.iter().any(|item| item.ends_with(&path)),
            "{setting}: {named:?}"
        );
        assert!(checkout.join(submodule).join(file).is_file());
        removed_with_force(&setup, &checkout);
    }
}

#[test]
fn an_edit_in_a_submodule_that_a_setting_hides_refuses_the_removal() {
    a_hidden_submodule_path_refuses("", "library", "library", "book.txt");
}

#[test]
fn a_new_file_in_a_submodule_that_a_setting_hides_refuses_the_removal() {
    a_hidden_submodule_path_refuses("", "library", "library", "new.txt");
}

#[test]
fn an_edit_in_a_submodule_of_a_submodule_that_a_setting_hides_refuses_the_removal() {
    a_hidden_submodule_path_refuses("library", "library/shelf", "shelf", "book.txt");
}

#[test]
fn a_new_file_in_a_submodule_that_shows_no_untracked_files_refuses_the_removal() {
    let library = ["app: ?? library/new.txt", "app:  M library"];
    let shelf = [
        "app:  M library/shelf",
        "app: ?? library/shelf/new.txt",
        "app:  M library",
    ];
    for (submodule, names) in [("library", &library[..]), ("library/shelf", &shelf)] {
        let (setup, checkout) = with_library();
        let dir = checkout.join(submodule);
        git(&dir, &["config", "status.showUntrackedFiles", "no"]);
        write(dir.join("new.txt"), "mine\n");
        assert_eq!(refusal_of_hidden(&setup, &checkout), names);
        removed_with_force(&setup, &checkout);
    }
}

/// Leaves one stash entry and no change in the submodule at `dir`.
pub(super) fn stash_in(dir: &Path) {
    write(dir.join("book.txt"), "stashed\n");
    git(dir, &["stash", "--quiet"]);
}

#[test]
fn a_stash_in_a_submodule_refuses_the_removal() {
    for submodule in ["library", "library/shelf"] {
        let (setup, checkout) = with_library();
        stash_in(&checkout.join(submodule));
        assert_eq!(
            refusal_of_hidden(&setup, &checkout),
            [format!(
                "app: the submodule {submodule} holds 1 stash entry"
            )]
        );
        removed_with_force(&setup, &checkout);
    }
}

#[test]
fn a_stash_in_a_submodule_whose_files_are_gone_refuses_the_removal() {
    let (setup, checkout) = with_library();
    stash_in(&checkout.join("library"));
    let deinit = ["submodule", "--quiet", "deinit", "--force", "library"];
    git(&checkout, &deinit);
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: the submodule library, whose files are gone, holds 1 stash entry"]
    );
    removed_with_force(&setup, &checkout);
}

#[test]
fn an_ignored_file_in_a_submodule_refuses_the_removal() {
    let (setup, checkout) = with_library();
    write(checkout.join(".git/modules/library/info/exclude"), ".env\n");
    write(checkout.join("library/.env"), "SECRET=1\n");
    assert_eq!(refusal_of_hidden(&setup, &checkout), ["app: library/.env"]);
    removed_with_force(&setup, &checkout);
}

#[test]
fn a_file_in_the_folder_of_an_uninitialised_submodule_refuses_the_removal() {
    let (setup, checkout) = with_library();
    let deinit = ["submodule", "--quiet", "deinit", "--force", "library"];
    git(&checkout, &deinit);
    write(checkout.join("library/notes.txt"), "mine\n");
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: git does not list the file library/notes.txt"]
    );
    removed_with_force(&setup, &checkout);
}

#[test]
fn an_empty_git_directory_in_the_folder_of_a_submodule_stops_a_removal_without_leave() {
    let (setup, checkout) = with_library();
    let deinit = ["submodule", "--quiet", "deinit", "--force", "library"];
    git(&checkout, &deinit);
    fs::create_dir_all(checkout.join("library/.git")).unwrap();
    write(checkout.join("library/notes.txt"), "mine\n");
    let refused = plan(&setup, WORKSPACE, NOTHING);
    let RemovalPlan::Unpushed { unread, .. } = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(unread, [Unread::SubmoduleDamaged("library".to_owned())]);
    assert!(checkout.join("library/notes.txt").exists());
    let removal = removed(&setup, WORKSPACE, EVERYTHING);
    assert_eq!(removal.warnings.len(), 1, "{:?}", removal.warnings);
    assert!(!checkout.exists());
}

/// Checks that git's failure to read the checkout stops a removal without
/// `--force`.
fn refused_by_git(setup: &Setup) {
    let refused = setup
        .workspaces
        .plan_removal(&WORKSPACE.parse().unwrap(), NOTHING)
        .unwrap_err();
    assert!(
        matches!(refused, Error::CommandFailed { .. }),
        "{refused:?}"
    );
}

#[test]
fn an_edit_of_a_file_that_the_index_hides_refuses_the_removal() {
    for (folder, file) in [("", "local.txt"), ("library/", "book.txt")] {
        for flag in ["skip-worktree", "assume-unchanged"] {
            let (setup, checkout) = with_library();
            let dir = checkout.join(folder);
            git(&dir, &["update-index", &format!("--{flag}"), file]);
            removed_plan_is_ready(&setup);
            write(dir.join(file), "edited\n");
            assert_eq!(
                refusal_of_hidden(&setup, &checkout),
                [format!(
                    "app: the file {folder}{file} is marked {flag} and has local edits"
                )]
            );
            removed_with_force(&setup, &checkout);
        }
    }
}

/// The names of files that a line of input to git holds as they are, or not,
/// and one that git converts when it stores it.
const NAMES: [&str; 6] = [
    "plain.txt",
    "with space.txt",
    "é.txt",
    "\"quoted\".txt",
    "two\nlines.txt",
    "converted.crlf",
];

/// Adds [`NAMES`] and `more` files to the checkout of a new workspace, and
/// marks each of them skip-worktree.
fn with_marked_files(more: usize) -> (Setup, PathBuf) {
    let (setup, checkout) = with_library();
    write(checkout.join(".gitattributes"), "*.crlf text eol=crlf\n");
    let mut names: Vec<String> = NAMES.map(str::to_owned).to_vec();
    names.extend((0..more).map(|index| format!("more{index}.txt")));
    for name in &names {
        write(checkout.join(name), "one\r\ntwo\r\n");
    }
    git(&checkout, &["add", "--all"]);
    git(&checkout, &["commit", "--quiet", "-m", "Add files"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    let mut mark = vec!["update-index", "--skip-worktree", "--"];
    mark.extend(names.iter().map(String::as_str));
    git(&checkout, &mark);
    (setup, checkout)
}

#[test]
fn each_edited_file_among_many_that_the_index_hides_refuses_the_removal() {
    let named =
        |name: &str| format!("app: the file {name} is marked skip-worktree and has local edits");
    for edited in NAMES {
        let (setup, checkout) = with_marked_files(3);
        removed_plan_is_ready(&setup);
        write(checkout.join(edited), "edited\n");
        assert_eq!(refusal(&setup), [named(edited)]);
    }
    // git reads none of the files together when it cannot read one of them.
    let (setup, checkout) = with_marked_files(3);
    let unreadable = checkout.join("more1.txt");
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    write(checkout.join("more2.txt"), "edited\n");
    assert_eq!(refusal(&setup), [named("more1.txt"), named("more2.txt")]);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the trace that git wrote"
)]
fn many_files_that_the_index_hides_cost_one_git_process() {
    let (setup, checkout) = with_marked_files(40);
    let trace = setup.fixture.dir.path().join("trace");
    let shown = trace.display().to_string();
    with_env(&[("GIT_TRACE2_EVENT", &shown)], || {
        Git.concealed(&checkout, &setup.workspaces.host)
    })
    .unwrap();
    let trace = fs::read_to_string(&trace).unwrap();
    let hashed = trace
        .lines()
        .filter(|line| line.contains("\"event\":\"start\"") && line.contains("hash-object"))
        .count();
    // Two names do not fit on a line.
    assert_eq!(hashed, 3);
}

/// Checks that nothing stops a removal without `--force`.
pub(super) fn removed_plan_is_ready(setup: &Setup) {
    let planned = plan(setup, WORKSPACE, NOTHING);
    assert!(matches!(planned, RemovalPlan::Ready(_)), "{planned:?}");
}

#[test]
fn an_operation_that_stands_paused_in_a_submodule_refuses_the_removal() {
    let (setup, checkout) = with_library();
    git(&checkout.join("library"), &["bisect", "start"]);
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: a bisect is paused in the submodule library"]
    );
    removed_with_force(&setup, &checkout);
}

#[test]
fn a_commit_in_a_submodule_with_a_git_directory_of_its_own_refuses_the_removal() {
    let (setup, checkout) = with_library();
    let shelf = setup.fixture.dir.path().canonicalize().unwrap();
    let shelf = shelf.join("shelf.git");
    let clone = ["clone", "--quiet", shelf.to_str().unwrap(), "own"];
    git(&checkout, &clone);
    let ident = ["-c", "advice.addEmbeddedRepo=false", "add", "own"];
    git(&checkout, &ident);
    git(&checkout, &["commit", "--quiet", "-m", "Add own"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    let own = checkout.join("own");
    let refused = plan(&setup, WORKSPACE, FORCE);
    let RemovalPlan::Unpushed {
        commits: 0, unread, ..
    } = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(unread, [Unread::SubmoduleOwnGitDir("own".to_owned())]);
    git(&own, &["checkout", "--quiet", "-b", "draft"]);
    git(&own, &["commit", "--quiet", "--allow-empty", "-m", "Mine"]);
    git(&own, &["checkout", "--quiet", "-"]);
    for allow in [NOTHING, FORCE] {
        let refused = plan(&setup, WORKSPACE, allow);
        let RemovalPlan::Unpushed { commits, held, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(commits, 1);
        let holder = " in refs/heads/draft of own";
        assert!(texts(&held)[0].ends_with(holder), "{held:?}");
    }
    removed(&setup, WORKSPACE, EVERYTHING);
    assert!(!checkout.exists());
}

#[test]
fn a_submodule_with_only_disposable_files_is_removed() {
    let (mut setup, checkout) = with_library();
    setup.workspaces = setup
        .workspaces
        .with_disposable(vec![PathGlob::parse("library/out/").unwrap()]);
    write(
        checkout.join(".git/modules/library/info/exclude"),
        "node_modules/\nout/\n",
    );
    for file in ["node_modules/a.js", "web/node_modules/b.js", "out/c.js"] {
        let path = checkout.join("library").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write(path, "built\n");
    }
    let removal = removed(&setup, WORKSPACE, NOTHING);
    assert_eq!(
        removal.disposable,
        [
            "app: library/node_modules/",
            "app: library/out/",
            "app: library/web/node_modules/"
        ]
    );
    assert!(!checkout.exists());
}

#[test]
fn a_repository_in_a_disposable_directory_of_a_submodule_refuses_the_removal() {
    let (setup, checkout) = with_library();
    write(
        checkout.join(".git/modules/library/info/exclude"),
        "node_modules/\n",
    );
    let nested = checkout.join("library/node_modules/kept");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: library/node_modules/"]
    );
}

#[test]
fn a_path_of_a_submodule_that_only_the_manifest_makes_disposable_waits_for_a_confirmation() {
    let (setup, checkout) = with_library();
    write(
        checkout.join("mxv.toml"),
        "disposable = [\"library/out/\"]\n",
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    write(checkout.join(".git/modules/library/info/exclude"), "out/\n");
    fs::create_dir(checkout.join("library/out")).unwrap();
    write(checkout.join("library/out/c.js"), "built\n");
    let RemovalPlan::Ready(removal) = plan(&setup, WORKSPACE, NOTHING) else {
        panic!("the removal is refused");
    };
    assert_eq!(removal.manifest, ["app: library/out/"]);
}

#[test]
fn work_that_git_hides_after_the_plan_stops_the_removal() {
    let (setup, checkout) = with_library();
    let RemovalPlan::Ready(removal) = plan(&setup, WORKSPACE, NOTHING) else {
        panic!("the removal is refused");
    };
    stash_in(&checkout.join("library"));
    let outcome = setup.workspaces.remove(removal).unwrap();
    assert!(
        matches!(outcome, RemovalOutcome::Changed(RemovalPlan::Dirty { .. })),
        "{outcome:?}"
    );
    assert!(checkout.exists());
}

#[test]
fn an_edit_that_the_index_hides_in_a_worktree_refuses_the_removal() {
    let mut setup = setup();
    let person = &setup.fixture.clone;
    write(person.join("local.txt"), "committed\n");
    git(person, &["add", "local.txt"]);
    git(person, &["commit", "--quiet", "-m", "Local"]);
    git(person, &["push", "--quiet", "origin", "main"]);
    // Without mirrors, a new workspace is a worktree.
    let state = setup.fixture.dir.path().canonicalize().unwrap();
    setup.workspaces = Workspaces::new(Store::new(state.join("records")), Git);
    let workspace = created(&setup, WORKSPACE);
    assert_eq!(workspace.kind, WorkspaceKind::Worktree);
    let checkout = workspace.checkouts[0].path.clone();
    git(&checkout, &["update-index", "--skip-worktree", "local.txt"]);
    write(checkout.join("local.txt"), "edited\n");
    assert_eq!(
        refusal_of_hidden(&setup, &checkout),
        ["app: the file local.txt is marked skip-worktree and has local edits"]
    );
    removed_with_force(&setup, &checkout);
}

#[test]
fn a_repository_that_the_callers_variables_name_does_not_answer_for_the_checkout() {
    let (setup, checkout) = with_library();
    write(checkout.join("notes.txt"), "mine\n");
    let other = setup.fixture.dir.path().canonicalize().unwrap();
    let other = other.join("shelf");
    let dir = other.join(".git").display().to_string();
    let tree = other.display().to_string();
    let index = other.join(".git/index").display().to_string();
    for variables in [
        vec![("GIT_DIR", dir.as_str())],
        vec![("GIT_DIR", dir.as_str()), ("GIT_WORK_TREE", tree.as_str())],
        vec![("GIT_WORK_TREE", tree.as_str())],
        vec![("GIT_COMMON_DIR", dir.as_str())],
        vec![("GIT_INDEX_FILE", index.as_str())],
    ] {
        let named = with_env(&variables, || refusal(&setup));
        assert_eq!(named, ["app: ?? notes.txt"], "{variables:?}");
    }
}

#[test]
fn a_submodule_that_git_cannot_read_stops_no_removal_with_every_leave() {
    for ignore in ["none", "all"] {
        let (setup, checkout) = with_library();
        git(&checkout, &["config", "diff.ignoreSubmodules", ignore]);
        write(
            checkout.join("library/.git"),
            "gitdir: ../.git/modules/gone\n",
        );
        write(checkout.join("notes.txt"), "mine\n");
        refused_by_git(&setup);
        let removal = removed(&setup, WORKSPACE, EVERYTHING);
        assert_eq!(removal.discarded, ["app: ?? notes.txt"]);
        let [warning] = removal.warnings.try_into().unwrap();
        assert!(warning.contains("cannot read a submodule"), "{warning}");
        assert!(!checkout.exists());
    }
}
