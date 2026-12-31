use super::checkout::UncountedSubmodule;
use super::*;

/// Returns the state of the checkout `app` on `branch` with `changes`.
fn checkout(branch: Option<&str>, changes: usize) -> CheckoutStateRow {
    CheckoutStateRow {
        name: "app".to_owned(),
        path: "/home/sam/mxv/triage/app".to_owned(),
        branch: branch.map(str::to_owned),
        commit: Some("098d40958fc4098d40958fc4098d40958fc4098d".to_owned()),
        changes: Some(changes),
        problem: None,
        uncounted_submodules: Vec::new(),
    }
}

/// Returns the summary of a workspace with `checkouts` and the repository's
/// manifest.
fn summary(checkouts: Vec<CheckoutStateRow>) -> StatusSummary {
    StatusSummary {
        manifest: ManifestRow::Repository,
        manifest_path: Some("/home/sam/mxv/triage/app/mxv.toml".to_owned()),
        manifest_paths: Vec::new(),
        manifest_error: None,
        manifest_error_code: None,
        warnings: Vec::new(),
        checkouts,
        pinned: false,
        reclaimed: None,
        deployed: Vec::new(),
    }
}

#[test]
fn the_short_summary_names_each_checkout_with_its_branch_and_its_changes() {
    let summary = summary(vec![
        checkout(Some("triage"), 0),
        checkout(Some("triage"), 1),
        checkout(Some("triage"), 3),
        checkout(None, 0),
    ]);
    assert_eq!(
        summary.brief(),
        "app is on triage, with no uncommitted or untracked entries.\n\
         app is on triage, with 1 uncommitted or untracked entry.\n\
         app is on triage, with 3 uncommitted or untracked entries.\n\
         app has a detached HEAD at 098d40958fc4, with no uncommitted or untracked entries."
    );
    assert!(!summary.brief().contains("/home/sam"));
}

#[test]
fn the_short_summary_keeps_every_line_that_reports_a_problem_or_a_mark() {
    let mut gone = checkout(None, 0);
    gone.problem = Some("its directory is gone".to_owned());
    let mut summary = summary(vec![gone]);
    summary.manifest_error = Some("line 3 is not TOML".to_owned());
    summary.warnings = vec!["mxv ignores [proceses.web]".to_owned()];
    summary.pinned = true;
    summary.reclaimed = Some(ReclaimedRow {
        processes: vec!["web".to_owned()],
    });
    let long = summary.to_string();
    let (manifest, others) = long.split_once('\n').unwrap();
    assert!(manifest.starts_with("The manifest is the repository's"));
    assert_eq!(summary.brief(), others);
    assert_eq!(others.lines().count(), 5, "{others}");
}

#[test]
fn a_summary_says_which_changes_the_count_leaves_out() {
    let mut app = checkout(Some("triage"), 1);
    app.uncounted_submodules = vec![UncountedSubmodule {
        path: "lib".to_owned(),
        reason: r#""lib" keeps its git directory in its own folder"#.to_owned(),
    }];
    let says = r#" The changes of the submodule "lib" are not counted, because "lib" keeps its git directory in its own folder."#;
    let summary = summary(vec![app]);
    for text in [summary.brief(), summary.to_string()] {
        assert!(text.contains(says), "{text}");
    }
    let whole = serde_json::to_string(&checkout(None, 0)).unwrap();
    assert!(!whole.contains("uncounted_submodules"), "{whole}");
}

#[test]
fn a_name_with_a_line_break_starts_no_line_of_its_own() {
    let mut checkout = checkout(Some("triage"), 0);
    checkout.name = "app\nnote".to_owned();
    assert_eq!(summary(vec![checkout]).brief().lines().count(), 1);
}
