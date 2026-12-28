//! That an archive which nobody was asked about, or whose question a person
//! answered, does nothing that the confirmed plan did not hold.

use std::fs;
use std::path::Path;

use super::*;

/// Returns a setup whose workspaces are clones of a mirror, with the
/// workspace `triage`, whose `mxv.toml` declares the ignored directory
/// `data/` disposable.
fn declared() -> (Setup, PathBuf) {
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
