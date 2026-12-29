//! That an archive which nobody was asked about, or whose question a person
//! answered, does nothing that the confirmed plan did not hold.

use std::fs;
use std::path::Path;

use super::*;

/// Returns a setup whose workspaces are clones of a mirror, with the
/// workspace `triage`, whose `mxv.toml` declares the ignored directory
/// `data/` disposable.
fn declared() -> (Setup, PathBuf) {
    crate::git::without_config_of_the_person();
    let mut setup = fresh();
    setup.workspaces = setup.workspaces.with_mirrors(setup.base.join("mirrors"));
    let checkout = setup.create().checkouts[0].path.clone();
    write(checkout.join(".gitignore"), "data/\n");
    write(checkout.join("mxv.toml"), "disposable = [\"data/\"]\n");
    git(&checkout, &["add", ".gitignore", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    (setup, checkout)
}

/// Writes a file in the directory that only `mxv.toml` declares disposable.
fn write_data(checkout: &Path) {
    fs::create_dir_all(checkout.join("data")).unwrap();
    write(checkout.join("data/rows.db"), "rows");
}

fn plan(setup: &Setup, force: bool) -> ArchivePlan {
    let options = ArchiveOptions::new(force, false);
    let planned = setup.lifecycle().plan_archive(&name(), options).unwrap();
    let ArchivePlanned::Ready(plan) = planned else {
        panic!("{planned:?}");
    };
    *plan
}

/// Checks that the archive of the plan that is made before `change` runs ends
/// as changed, and that the workspace is whole.
fn changes_nothing(force: bool, change: impl FnOnce(&Path)) {
    let (setup, checkout) = declared();
    let plan = plan(&setup, force);
    assert!(plan.removal.manifest.is_empty() && plan.lost.is_empty());
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    change(&checkout);

    let asked = VolumesAsked::default().as_planned(false);
    let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

    assert!(matches!(outcome, Archived::Changed), "{outcome:?}");
    assert!(checkout.join("mxv.toml").is_file());
    assert!(setup.record_exists());
    assert_eq!(setup.archive_record(), None);
}

#[test]
fn a_declared_path_that_appears_after_the_plan_keeps_the_workspace() {
    changes_nothing(false, write_data);
}

#[test]
fn declared_browser_test_output_that_appears_after_the_plan_keeps_the_workspace() {
    let (setup, checkout) = declared();
    write(checkout.join(".gitignore"), "test-results/\n");
    write(
        checkout.join("mxv.toml"),
        "disposable = [\"test-results/\"]\n",
    );
    git(&checkout, &["commit", "--quiet", "-am", "Test output"]);
    let plan = plan(&setup, false);
    assert!(plan.removal.manifest.is_empty());
    let trace = checkout.join("test-results/trace.zip");
    fs::create_dir_all(checkout.join("test-results")).unwrap();
    write(&trace, "token");

    let asked = VolumesAsked::default().as_planned(false);
    let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

    assert!(matches!(outcome, Archived::Changed), "{outcome:?}");
    assert_eq!(fs::read_to_string(&trace).unwrap(), "token");
    assert_eq!(setup.archive_record(), None);
}

#[test]
fn an_item_that_force_would_lose_and_that_appears_after_the_plan_keeps_the_workspace() {
    changes_nothing(true, |checkout| {
        let nested = checkout.join("nested");
        fs::create_dir_all(&nested).unwrap();
        git(&nested, &["init", "--quiet"]);
    });
}

#[test]
fn a_warning_that_appears_after_the_plan_keeps_the_workspace() {
    changes_nothing(false, |checkout| {
        fs::create_dir_all(checkout.join(".git/hooks")).unwrap();
        write(checkout.join(".git/hooks/pre-push"), "#!/bin/sh\n");
    });
}

#[test]
fn a_plan_that_still_holds_what_the_caller_saw_is_archived() {
    let (setup, checkout) = declared();
    write_data(&checkout);
    fs::create_dir_all(checkout.join(".git/hooks")).unwrap();
    write(checkout.join(".git/hooks/pre-push"), "#!/bin/sh\n");
    let plan = plan(&setup, false);
    assert_eq!(plan.removal.manifest, ["app: data/"]);
    // Work that an archive keeps is no reason to stop.
    write(checkout.join("notes.md"), "mine\n");

    let asked = VolumesAsked::default().as_planned(true);
    let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
}

#[test]
fn an_archive_that_a_sweep_or_yes_allows_goes_on_when_only_a_warning_is_new() {
    let (setup, checkout) = declared();
    let plan = plan(&setup, false);
    fs::create_dir_all(checkout.join(".git/hooks")).unwrap();
    write(checkout.join(".git/hooks/pre-push"), "#!/bin/sh\n");

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
}

#[test]
fn a_declared_path_that_appears_after_the_comparison_under_the_lock_is_never_deleted() {
    let (setup, checkout) = declared();
    let plan = plan(&setup, false);
    // The in-use check runs after the comparison and before the archive.
    let lifecycle = setup.lifecycle().with_in_use(|workspace| {
        write_data(&workspace.checkouts[0].path);
        Ok(None)
    });

    let asked = VolumesAsked::default().as_planned(false);
    let outcome = lifecycle.archive(plan, &asked).unwrap();

    assert!(matches!(outcome, Archived::Refused(_)), "{outcome:?}");
    assert_eq!(
        fs::read_to_string(checkout.join("data/rows.db")).unwrap(),
        "rows"
    );
    assert_eq!(setup.archive_record(), None);
}

/// Changes the checkout at the path that it is given.
type Change = fn(&Path);

/// What another process can change in a clone while an archive runs, each of
/// which a restore would not bring back.
const LATE: [(&str, Change); 7] = [
    ("a hook", |checkout| {
        fs::create_dir_all(checkout.join(".git/hooks")).unwrap();
        write(checkout.join(".git/hooks/pre-push"), "#!/bin/sh\n");
    }),
    ("a key", |checkout| {
        git(checkout, &["config", "alias.mine", "status"]);
    }),
    ("a value", |checkout| {
        git(checkout, &["config", "user.name", "Another"]);
    }),
    ("a linked worktree", |checkout| {
        let to = checkout.parent().unwrap().parent().unwrap().join("linked");
        let to = to.to_str().unwrap();
        git(checkout, &["worktree", "add", "--quiet", "--detach", to]);
    }),
    ("an attribute rule", |checkout| {
        fs::create_dir_all(checkout.join(".git/info")).unwrap();
        write(checkout.join(".git/info/attributes"), "*.md diff\n");
    }),
    ("line endings that git converts", |checkout| {
        write(checkout.join("notes.txt"), "one\r\n");
    }),
    ("stricter permissions", |checkout| {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::Permissions::from_mode(0o600);
        fs::set_permissions(checkout.join("notes.txt"), mode).unwrap();
    }),
];

/// Returns a setup whose clone has a key of its own and an uncommitted file
/// under an attribute that converts line endings.
fn ready() -> (Setup, PathBuf) {
    let (setup, checkout) = declared();
    git(&checkout, &["config", "user.name", "Someone"]);
    write(checkout.join(".gitattributes"), "*.txt text\n");
    git(&checkout, &["add", ".gitattributes"]);
    git(&checkout, &["commit", "--quiet", "-m", "Attributes"]);
    write(checkout.join("notes.txt"), "one\n");
    (setup, checkout)
}

#[test]
fn what_a_restore_would_not_bring_back_and_that_appears_during_the_archive_keeps_the_workspace() {
    for (what, change) in LATE {
        for step in ["wip", "before-move:app"] {
            // With `--yes` and in a sweep the caller sees no plan, and the
            // archive stops here all the same.
            for asked in [
                VolumesAsked::default().as_planned(false),
                VolumesAsked::default(),
            ] {
                let (setup, checkout) = ready();
                let plan = plan(&setup, false);
                let at = checkout.clone();
                set_hook(move |now| {
                    if now == step {
                        change(&at);
                    }
                    Ok(())
                });
                let outcome = setup.lifecycle().archive(plan, &asked).unwrap();
                HOOK.with(|hook| *hook.borrow_mut() = None);
                assert!(
                    matches!(outcome, Archived::Refused(_)),
                    "{what} at {step}: {outcome:?}"
                );
                assert!(checkout.join("notes.txt").is_file(), "{what} at {step}");
                assert_eq!(setup.archive_record(), None, "{what} at {step}");
            }
        }
    }
}

#[test]
fn a_hook_that_appears_between_the_comparison_and_the_archive_keeps_the_workspace() {
    let (setup, checkout) = ready();
    let plan = plan(&setup, false);
    // The in-use check runs after the comparison and before the archive.
    let lifecycle = setup.lifecycle().with_in_use(|workspace| {
        let hooks = workspace.checkouts[0].path.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        write(hooks.join("pre-push"), "#!/bin/sh\n");
        Ok(None)
    });

    let outcome = lifecycle.archive(plan, &VolumesAsked::default()).unwrap();

    let Archived::Refused(refusal) = outcome else {
        panic!("{outcome:?}");
    };
    let shown = format!("{refusal:?}");
    assert!(shown.contains("new hook"), "{shown}");
    assert!(!shown.contains("Someone"), "{shown}");
    assert!(checkout.join(".git/hooks/pre-push").is_file());
}

#[test]
fn a_value_or_a_file_that_no_warning_shows_and_that_changes_after_the_plan_keeps_the_workspace() {
    let changes: [Change; 2] = [
        |checkout| {
            git(checkout, &["config", "user.name", "Another"]);
        },
        // The warning names 20 files and counts the others.
        |checkout| {
            fs::remove_file(checkout.join("file-28.txt")).unwrap();
            write(checkout.join("file-29.txt"), "one\r\n");
        },
    ];
    for change in changes {
        let (setup, checkout) = ready();
        for number in 0..29 {
            write(checkout.join(format!("file-{number:02}.txt")), "one\r\n");
        }
        let plan = plan(&setup, false);
        assert!(plan.warnings.join("").contains("and 9 more"));
        change(&checkout);

        let asked = VolumesAsked::default().as_planned(false);
        let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

        assert!(matches!(outcome, Archived::Changed), "{outcome:?}");
        assert!(checkout.join("notes.txt").is_file());
    }
}
