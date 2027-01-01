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
    setup.workspaces.mirrors = setup.base.join("mirrors");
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

    let asked = VolumesAsked::default().as_planned();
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

    let asked = VolumesAsked::default().as_planned();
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

    let asked = VolumesAsked::default().as_planned();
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

/// Changes the checkout at the path that it is given.
type Change = fn(&Path);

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

        let asked = VolumesAsked::default().as_planned();
        let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

        assert!(matches!(outcome, Archived::Changed), "{outcome:?}");
        assert!(checkout.join("notes.txt").is_file());
    }
}
