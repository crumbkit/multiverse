#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;

use crate::disposable::PathGlob;
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::store::Store;
use crate::testing::{Fixture, fixture, git, write};
use crate::workspaces::{Mode, NewOutcome, Workspaces};

use super::{Cloned, UNSUPPORTED};

/// A fixture repository that ignores `node_modules/` and `target/` and
/// holds both, the workspaces of it, and the root to create them in.
struct Setup {
    fixture: Fixture,
    _state: TempDir,
    root: PathBuf,
    workspaces: Workspaces<Git>,
}

fn setup() -> Setup {
    let fixture = fixture();
    write(
        fixture.clone.join(".git/info/exclude"),
        "node_modules/\ntarget/\n",
    );
    fs::create_dir_all(fixture.clone.join("node_modules/left-pad")).unwrap();
    write(
        fixture.clone.join("node_modules/left-pad/index.js"),
        "module.exports = pad;",
    );
    fs::create_dir_all(fixture.clone.join("target/debug")).unwrap();
    write(fixture.clone.join("target/debug/app"), "binary");
    let state = tempfile::tempdir().unwrap();
    let base = state.path().canonicalize().unwrap();
    Setup {
        workspaces: Workspaces::new(Store::new(base.join("state")), Git, base.join("mirrors")),
        root: base.join("mxv"),
        _state: state,
        fixture,
    }
}

fn created(setup: &Setup, mode: Mode) -> Workspace {
    let name: WorkspaceName = "reading-list".parse().unwrap();
    let outcome = setup
        .workspaces
        .create(&setup.root, &name, &setup.fixture.clone, mode)
        .unwrap();
    let (NewOutcome::Created(workspace) | NewOutcome::Planned(workspace)) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

fn globs(texts: &[&str]) -> Vec<PathGlob> {
    texts
        .iter()
        .map(|text| PathGlob::parse(text).unwrap())
        .collect()
}

/// Reports whether `cloned` says that the file system cannot clone, in
/// which case the test has nothing more to check.
fn unsupported(cloned: &Cloned) -> bool {
    cloned
        .warning
        .as_deref()
        .is_some_and(|warning| warning.contains(UNSUPPORTED))
}

#[test]
fn a_new_checkout_gets_a_clone_of_the_ignored_node_modules_and_never_target() {
    let setup = setup();
    let workspace = created(&setup, Mode::Change);
    let checkout = &workspace.checkouts[0].path;
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["*/"]), Mode::Change)
        .unwrap();
    assert!(!checkout.join("target").exists(), "target/ was cloned");
    if unsupported(&cloned) {
        assert!(!checkout.join("node_modules").exists());
        return;
    }
    assert_eq!(cloned.paths, ["app: node_modules/"], "{cloned:?}");
    assert_eq!(cloned.warning, None);
    assert_eq!(
        fs::read_to_string(checkout.join("node_modules/left-pad/index.js")).unwrap(),
        "module.exports = pad;"
    );
}

#[test]
fn a_dry_run_names_the_directories_it_would_clone_and_clones_nothing() {
    let setup = setup();
    let workspace = created(&setup, Mode::DryRun);
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["node_modules/"]), Mode::DryRun)
        .unwrap();
    assert_eq!(cloned.paths, ["app: node_modules/"]);
    assert_eq!(cloned.warning, None);
    assert!(!workspace.path.exists());
}

#[test]
fn a_directory_that_no_glob_names_is_not_cloned() {
    let setup = setup();
    let workspace = created(&setup, Mode::Change);
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["web/node_modules/"]), Mode::Change)
        .unwrap();
    assert!(cloned.paths.is_empty(), "{cloned:?}");
    assert!(!workspace.checkouts[0].path.join("node_modules").exists());
}

#[test]
fn a_directory_whose_parent_is_missing_from_the_checkout_is_not_cloned() {
    let setup = setup();
    fs::create_dir_all(setup.fixture.clone.join("scratch/node_modules/x")).unwrap();
    write(setup.fixture.clone.join("scratch/node_modules/x/i.js"), "");
    let workspace = created(&setup, Mode::Change);
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["node_modules/"]), Mode::Change)
        .unwrap();
    assert!(
        !cloned.paths.iter().any(|path| path.contains("scratch")),
        "{cloned:?}"
    );
    assert!(!workspace.checkouts[0].path.join("scratch").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_clone_that_fails_with_enotsup_warns_that_the_file_system_cannot_clone() {
    let error = std::io::Error::from_raw_os_error(libc::ENOTSUP);
    let text = super::warning(std::path::Path::new("/w/app"), "node_modules/", &error);
    assert!(text.contains(super::UNSUPPORTED), "{text}");
}

/// Returns the warning of `cloned`, or `None` when the file system cannot
/// clone, in which case the test has nothing to check.
fn skipped(cloned: &Cloned) -> Option<&str> {
    (!unsupported(cloned)).then(|| cloned.warning.as_deref().unwrap())
}

#[test]
fn a_directory_below_a_symbolic_link_of_the_checkout_is_not_cloned() {
    let setup = setup();
    let source = setup.fixture.clone.join("web/node_modules/x");
    fs::create_dir_all(&source).unwrap();
    write(source.join("i.js"), "x");
    let workspace = created(&setup, Mode::Change);
    let checkout = &workspace.checkouts[0].path;
    let outside = setup.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, checkout.join("web")).unwrap();
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["node_modules/"]), Mode::Change)
        .unwrap();
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{cloned:?}");
    let Some(warning) = skipped(&cloned) else {
        return;
    };
    assert_eq!(cloned.paths, ["app: node_modules/"]);
    assert!(warning.contains("\"app: web/node_modules/\""), "{warning}");
    assert!(warning.contains("symbolic link"), "{warning}");
}

#[test]
fn a_directory_that_the_checkout_does_not_ignore_is_not_cloned() {
    let setup = setup();
    write(setup.fixture.clone.join(".gitignore"), ".secrets/\n");
    fs::create_dir_all(setup.fixture.clone.join(".secrets")).unwrap();
    write(setup.fixture.clone.join(".secrets/key"), "k");
    let workspace = created(&setup, Mode::Change);
    let cloned = setup
        .workspaces
        .clone_ignored(
            &workspace,
            &globs(&["node_modules/", ".secrets/"]),
            Mode::Change,
        )
        .unwrap();
    let checkout = &workspace.checkouts[0].path;
    assert!(!checkout.join(".secrets").exists(), "{cloned:?}");
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
    let Some(warning) = skipped(&cloned) else {
        return;
    };
    assert_eq!(cloned.paths, ["app: node_modules/"]);
    assert!(warning.contains("\"app: .secrets/\""), "{warning}");
    assert!(warning.contains("does not ignore"), "{warning}");
}

#[test]
fn a_name_that_git_reads_as_a_pattern_is_cloned_by_its_own_name() {
    let setup = setup();
    write(setup.fixture.clone.join(".git/info/exclude"), "vendor/\n");
    for dir in [":!odd/vendor", "-x/vendor"] {
        fs::create_dir_all(setup.fixture.clone.join(dir)).unwrap();
        write(setup.fixture.clone.join(dir).join("a"), "a");
    }
    let workspace = created(&setup, Mode::Change);
    let checkout = &workspace.checkouts[0].path;
    for dir in [":!odd", "-x"] {
        fs::create_dir_all(checkout.join(dir)).unwrap();
    }
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["vendor/"]), Mode::Change)
        .unwrap();
    if unsupported(&cloned) {
        return;
    }
    assert_eq!(cloned.paths, ["app: -x/vendor/", "app: :!odd/vendor/"]);
    assert_eq!(cloned.warning, None);
}

/// Puts the directory `.secrets/` with the files `key` and `other` and the
/// directory `node_modules/` into the person's repository, which ignores
/// both, and `rules` as the `.gitignore` of a new checkout. Returns what mxv
/// clones, or `None` when the file system cannot clone, and the checkout.
fn cloned_under(setup: &Setup, rules: &str) -> (Option<Cloned>, PathBuf) {
    let source = &setup.fixture.clone;
    write(source.join(".git/info/exclude"), "");
    write(source.join(".gitignore"), "node_modules/\n.secrets/\n");
    fs::create_dir_all(source.join(".secrets/deep")).unwrap();
    for file in ["key", "other", "deep/file"] {
        write(source.join(".secrets").join(file), "text");
    }
    let workspace = created(setup, Mode::Change);
    let checkout = workspace.checkouts[0].path.clone();
    write(
        checkout.join(".gitignore"),
        format!("node_modules/\n{rules}"),
    );
    git(&checkout, &["add", ".gitignore"]);
    git(&checkout, &["commit", "--quiet", "-m", "Rules"]);
    let cloned = setup
        .workspaces
        .clone_ignored(
            &workspace,
            &globs(&["node_modules/", ".secrets/"]),
            Mode::Change,
        )
        .unwrap();
    // git offers nothing to a commit, whatever mxv cloned.
    git(&checkout, &["add", "--all"]);
    assert_eq!(git(&checkout, &["status", "--porcelain"]), "", "{rules}");
    ((!unsupported(&cloned)).then_some(cloned), checkout)
}

#[test]
fn a_directory_with_a_file_that_git_would_commit_is_not_cloned() {
    for rules in [
        ".secrets/*\n!.secrets/key\n",
        ".secrets/**\n!.secrets/key\n",
    ] {
        let setup = setup();
        let (cloned, checkout) = cloned_under(&setup, rules);
        assert!(!checkout.join(".secrets").exists(), "{rules}");
        let Some(cloned) = cloned else {
            continue;
        };
        assert_eq!(cloned.paths, ["app: node_modules/"], "{rules}");
        let warning = cloned.warning.unwrap();
        assert!(warning.contains("\"app: .secrets/\""), "{warning}");
        assert!(warning.contains("git could commit one"), "{warning}");
    }
}

#[test]
fn a_directory_that_brings_rules_of_its_own_is_not_cloned_unless_it_is_ignored_itself() {
    for (file, rules, whole) in [
        (".gitignore", ".secrets/*\n", false),
        (".GITIGNORE", ".secrets/*\n", false),
        (".gitignore", ".secrets/\n", true),
    ] {
        let setup = setup();
        fs::create_dir_all(setup.fixture.clone.join(".secrets")).unwrap();
        write(setup.fixture.clone.join(".secrets").join(file), "!key\n");
        let (cloned, checkout) = cloned_under(&setup, rules);
        let Some(cloned) = cloned else {
            continue;
        };
        assert_eq!(checkout.join(".secrets/key").exists(), whole, "{rules}");
        assert_eq!(cloned.warning.is_none(), whole, "{cloned:?}");
    }
}

#[test]
fn a_directory_of_which_git_would_commit_nothing_is_cloned() {
    for rules in [
        ".secrets/\n",
        ".secrets/*\n",
        ".secrets/**\n",
        ".secrets/\n!.secrets/key\n",
    ] {
        let setup = setup();
        let (cloned, checkout) = cloned_under(&setup, rules);
        let Some(cloned) = cloned else {
            continue;
        };
        assert_eq!(cloned.paths, ["app: .secrets/", "app: node_modules/"]);
        assert_eq!(cloned.warning, None, "{rules}");
        assert!(checkout.join(".secrets/deep/file").exists(), "{rules}");
    }
}

/// Clones the ignored directories `a/node_modules/`, `b/node_modules/` and
/// `c/node_modules/` into a new checkout that holds `a` and `c`, and in which
/// `change` puts something else at `b`. Checks that only the middle one is
/// left out, and returns the warning.
fn cloned_around(change: impl Fn(&Setup, &PathBuf)) -> Option<String> {
    let setup = setup();
    for dir in ["a", "b", "c"] {
        let dir = setup.fixture.clone.join(dir).join("node_modules");
        fs::create_dir_all(&dir).unwrap();
        write(dir.join("i.js"), "i");
    }
    let workspace = created(&setup, Mode::Change);
    let checkout = &workspace.checkouts[0].path;
    for dir in ["a", "c"] {
        fs::create_dir(checkout.join(dir)).unwrap();
    }
    change(&setup, checkout);
    let cloned = setup
        .workspaces
        .clone_ignored(&workspace, &globs(&["node_modules/"]), Mode::Change)
        .unwrap();
    assert!(!checkout.join("b/node_modules").exists());
    if unsupported(&cloned) {
        return None;
    }
    assert_eq!(
        cloned.paths,
        [
            "app: a/node_modules/",
            "app: c/node_modules/",
            "app: node_modules/"
        ],
        "{cloned:?}"
    );
    let warning = cloned.warning.unwrap();
    assert!(warning.contains("\"app: b/node_modules/\""), "{warning}");
    Some(warning)
}

#[test]
fn a_file_in_the_place_of_a_parent_directory_leaves_out_that_directory_alone() {
    let warning = cloned_around(|_, checkout| write(checkout.join("b"), "a file"));
    if let Some(warning) = warning {
        assert!(warning.contains("has a file where"), "{warning}");
    }
}

#[test]
fn a_submodule_in_the_place_of_a_parent_directory_leaves_out_that_directory_alone() {
    let warning = cloned_around(|setup, checkout| {
        let commit = git(&setup.fixture.clone, &["rev-parse", "HEAD"]);
        let entry = format!("160000,{},b", commit.trim());
        git(checkout, &["update-index", "--add", "--cacheinfo", &entry]);
        fs::create_dir(checkout.join("b")).unwrap();
    });
    if let Some(warning) = warning {
        assert!(warning.contains("submodule"), "{warning}");
    }
}
