//! The tests of what an archive does with browser-test output and with the
//! other paths that only a repository's `mxv.toml` declares disposable.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::disposable::TEST_OUTPUT;

/// The options of `mxv archive --yes`.
fn yes() -> ArchiveOptions {
    ArchiveOptions::default()
        .with_test_output(TestOutput::Delete)
        .with_declared(DeclaredPaths::Keep)
}

/// The steps before the archive moves the checkout at which a kill can stop
/// it.
const STEPS_BEFORE: [&str; 8] = [
    "state",
    "record",
    "wip",
    "pins",
    "ignored",
    "root",
    "host",
    "before-move:app",
];

/// The later steps at which a kill can stop it.
const STEPS_AFTER: [&str; 6] = [
    "moved:app",
    "cleared:app",
    "retired:app",
    "delete",
    "retired",
    "removed",
];

impl Setup {
    /// Makes git ignore `rules` in the checkout, and commits an `mxv.toml`
    /// that declares `declared` disposable.
    fn ignoring(&self, rules: &str, declared: &[&str]) {
        let path = ["rev-parse", "--git-path", "info/exclude"];
        let exclude = self.checkout().join(git(&self.checkout(), &path).trim());
        fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        write(exclude, rules);
        let globs: Vec<String> = declared.iter().map(|glob| format!("{glob:?}")).collect();
        write(
            self.checkout().join("mxv.toml"),
            format!("disposable = [{}]\n", globs.join(", ")),
        );
        git(&self.checkout(), &["add", "mxv.toml"]);
        git(&self.checkout(), &["commit", "--quiet", "-m", "Manifest"]);
    }

    /// Writes `text` to the file `relative` of the checkout.
    fn put(&self, relative: &str, text: &str) {
        let path = self.checkout().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write(path, text);
    }

    /// Returns the text of the file `relative` of the checkout, or `None`
    /// when it is not there.
    fn text(&self, relative: &str) -> Option<String> {
        fs::read_to_string(self.checkout().join(relative)).ok()
    }

    /// Archives with `options`, and returns the disposable directories that
    /// the result names.
    fn deleted_with(&self, options: ArchiveOptions) -> Vec<String> {
        let plan = self.plan(options);
        let outcome = self.workspaces.archive(&self.archives, plan).unwrap();
        let ArchiveOutcome::Retired {
            mut archive,
            disposable,
            ..
        } = outcome
        else {
            panic!("{outcome:?}");
        };
        self.workspaces
            .finish_archive(&self.archives, &mut archive)
            .unwrap();
        disposable.into_iter().map(|found| found.path).collect()
    }
}

/// Returns the archived path of each ignored file that `archive` keeps.
fn kept(archive: &Archive) -> Vec<String> {
    archive
        .ignored
        .iter()
        .map(|entry| entry.path.clone())
        .collect()
}

#[test]
fn an_archive_of_a_clone_that_deletes_test_output_deletes_each_name() {
    each_name_is_deleted(Kind::Clone);
}

#[test]
fn an_archive_of_a_worktree_that_deletes_test_output_deletes_each_name() {
    each_name_is_deleted(Kind::Worktree);
}

/// Checks that an archive of a workspace of the kind `made` deletes each name
/// of test output, declared or not, and that a restore leaves it out.
fn each_name_is_deleted(made: Kind) {
    for name in TEST_OUTPUT {
        for declared in [false, true] {
            let what = format!("{made:?} {name}, declared: {declared}");
            let setup = setup(made);
            setup.create();
            let glob = format!("{name}/");
            let globs: &[&str] = if declared { &[&glob] } else { &[] };
            setup.ignoring(&format!("{glob}\n.env\n"), globs);
            setup.put(&format!("{name}/trace.zip"), "token");
            setup.put(&format!("web/{name}/deep/trace.zip"), "token");
            setup.put(".env", "KEY=1\n");
            let deleted = setup.deleted_with(yes());
            assert_eq!(deleted, [glob.clone(), format!("web/{glob}")], "{what}");
            assert_eq!(kept(&setup.record().unwrap()), ["app/.env"], "{what}");
            setup.restore();
            assert_eq!(setup.text(".env").as_deref(), Some("KEY=1\n"), "{what}");
            assert!(!setup.checkout().join(name).exists(), "{what}");
            assert!(!setup.checkout().join("web").exists(), "{what}");
        }
    }
}

#[test]
fn the_default_options_keep_undeclared_test_output_and_delete_what_is_declared() {
    let undeclared = setup(Kind::Clone);
    undeclared.create();
    undeclared.ignoring("test-results/\n", &[]);
    undeclared.put("test-results/trace.zip", "token");
    let plan = undeclared.plan(ArchiveOptions::default());
    assert!(plan.disposable.is_empty(), "{:?}", plan.disposable);
    undeclared.archive();
    undeclared.restore();
    assert_eq!(
        undeclared.text("test-results/trace.zip").as_deref(),
        Some("token")
    );

    let declared = setup(Kind::Clone);
    declared.create();
    declared.ignoring("test-results/\ndata/\n", &["test-results/", "data/"]);
    declared.put("test-results/trace.zip", "token");
    declared.put("data/pg.db", "rows");
    let plan = declared.plan(ArchiveOptions::default());
    assert_eq!(
        plan.removal.manifest,
        ["app: data/", "app: test-results/"],
        "the question names both"
    );
    assert_eq!(
        declared.deleted_with(ArchiveOptions::default()),
        ["data/", "test-results/"]
    );
}

#[test]
fn a_test_folder_that_git_does_not_ignore_comes_back_as_untracked_work() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.put("test-results/trace.zip", "mine");
    assert!(setup.deleted_with(yes()).is_empty());
    setup.restore();
    assert_eq!(
        setup.text("test-results/trace.zip").as_deref(),
        Some("mine")
    );
}

#[test]
fn a_test_folder_that_holds_a_tracked_file_keeps_its_ignored_files() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.put("test-results/baseline.txt", "tracked");
    git(&setup.checkout(), &["add", "test-results/baseline.txt"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Baseline"]);
    setup.ignoring("test-results/\n", &["test-results/"]);
    setup.put("test-results/trace.zip", "mine");
    setup.put("test-results/deep/trace.zip", "mine");
    assert!(
        !setup
            .deleted_with(yes())
            .contains(&"test-results/".to_owned())
    );
    setup.restore();
    assert_eq!(
        setup.text("test-results/baseline.txt").as_deref(),
        Some("tracked")
    );
    assert_eq!(
        setup.text("test-results/trace.zip").as_deref(),
        Some("mine")
    );
}

#[test]
fn a_test_folder_whose_files_alone_are_ignored_is_kept() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("*.zip\n", &[]);
    setup.put("test-results/trace.zip", "mine");
    assert!(setup.deleted_with(yes()).is_empty());
    assert_eq!(
        kept(&setup.record().unwrap()),
        ["app/test-results/trace.zip"]
    );
    setup.restore();
    assert_eq!(
        setup.text("test-results/trace.zip").as_deref(),
        Some("mine")
    );
}

#[test]
fn a_test_folder_that_holds_a_repository_refuses_and_stays() {
    for bare in [false, true] {
        let setup = setup(Kind::Clone);
        setup.create();
        setup.ignoring("test-results/\n", &["test-results/"]);
        let nested = setup.checkout().join("test-results/deep/repo");
        fs::create_dir_all(&nested).unwrap();
        let args: &[&str] = if bare {
            &["init", "--quiet", "--bare"]
        } else {
            &["init", "--quiet"]
        };
        git(&nested, args);
        let refusal = setup.refusal(yes());
        let ArchiveRefusal::Unkeepable(found) = &refusal else {
            panic!("{refusal:?}");
        };
        assert!(
            found
                .items
                .iter()
                .any(|item| item.to_string().contains("test-results")),
            "{found:?}"
        );
        assert!(nested.is_dir());
    }
}

#[test]
fn a_link_named_like_a_test_folder_comes_back_and_its_target_stays_whole() {
    // The rule without `/` ignores the link, and the one with `/` matches
    // only a directory, so git reports the link as untracked.
    for rule in ["test-results\n", "test-results/\n"] {
        let setup = setup(Kind::Clone);
        setup.create();
        setup.ignoring(rule, &["test-results/"]);
        let target = setup.base.join("elsewhere");
        fs::create_dir_all(&target).unwrap();
        write(target.join("mine.txt"), "mine");
        std::os::unix::fs::symlink(&target, setup.checkout().join("test-results")).unwrap();
        assert!(setup.deleted_with(yes()).is_empty(), "{rule}");
        assert!(!setup.checkout().exists(), "{rule}");
        assert_eq!(
            fs::read_to_string(target.join("mine.txt")).unwrap(),
            "mine",
            "{rule}"
        );
        setup.restore();
        assert_eq!(
            fs::read_link(setup.checkout().join("test-results")).unwrap(),
            target,
            "{rule}"
        );
    }
}

#[test]
fn a_link_inside_a_deleted_test_folder_goes_and_its_target_stays_whole() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("test-results/\n", &[]);
    let target = setup.base.join("elsewhere");
    fs::create_dir_all(&target).unwrap();
    write(target.join("mine.txt"), "mine");
    setup.put("test-results/trace.zip", "token");
    std::os::unix::fs::symlink(&target, setup.checkout().join("test-results/latest")).unwrap();
    assert_eq!(setup.deleted_with(yes()), ["test-results/"]);
    assert_eq!(fs::read_to_string(target.join("mine.txt")).unwrap(), "mine");
}

#[test]
fn an_option_to_keep_declared_paths_keeps_them_and_restore_writes_them_back() {
    for made in [Kind::Clone, Kind::Worktree] {
        let setup = setup(made);
        setup.create();
        write(setup.checkout().join(".gitignore"), "data/\ntarget/\n");
        write(
            setup.checkout().join("mxv.toml"),
            "disposable = [\"data/\"]\n",
        );
        git(&setup.checkout(), &["add", ".gitignore", "mxv.toml"]);
        git(&setup.checkout(), &["commit", "--quiet", "-m", "Manifest"]);
        setup.put("data/pg.db", "rows");
        setup.put("data/deep/wal", "log");
        setup.put("target/debug/app", "built");
        let plan = setup.plan(yes());
        assert!(plan.removal.manifest.is_empty());
        assert!(plan.uncommitted[0].changes.is_empty(), "{made:?}");
        assert_eq!(setup.deleted_with(yes()), ["target/"], "{made:?}");
        assert_eq!(
            kept(&setup.record().unwrap()),
            ["app/data/deep/wal", "app/data/pg.db"]
        );
        setup.restore();
        assert_eq!(setup.text("data/pg.db").as_deref(), Some("rows"));
        assert_eq!(setup.text("data/deep/wal").as_deref(), Some("log"));
    }
}

#[test]
fn a_kept_declared_path_meets_the_limits_of_every_ignored_file() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("data/\ntest-results/\n", &["data/", "test-results/"]);
    setup.put("test-results/video.webm", "far over the limit");
    setup.put("data/small", "ok");
    let options = yes().with_max_file(4);
    assert!(matches!(setup.planned(options), ArchivePlanned::Ready(_)));
    setup.put("data/large", "far over the limit");
    let refusal = setup.refusal(options);
    let ArchiveRefusal::Unkeepable(found) = &refusal else {
        panic!("{refusal:?}");
    };
    let items: Vec<String> = found.items.iter().map(ToString::to_string).collect();
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(items[0].contains("data/large"), "{items:?}");
    // The archive with `--force` that the refusal offers a person deletes
    // each declared path, so the refusal still names them.
    assert_eq!(found.manifest, ["app: data/", "app: test-results/"]);

    let nested = setup.checkout().join("data/repo");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    let refusal = format!("{:?}", setup.refusal(yes()));
    assert!(refusal.contains("data"), "{refusal}");
}

#[test]
fn a_deleted_test_folder_is_neither_uncommitted_work_nor_lost() {
    for (declared, force) in [(false, false), (false, true), (true, false), (true, true)] {
        let setup = setup(Kind::Clone);
        setup.create();
        let globs: &[&str] = if declared { &["test-results/"] } else { &[] };
        setup.ignoring("test-results/\n", globs);
        setup.put("test-results/trace.zip", "token");
        let options = ArchiveOptions::new(force, false)
            .with_test_output(TestOutput::Delete)
            .with_declared(if force {
                DeclaredPaths::Delete
            } else {
                DeclaredPaths::Keep
            });
        let plan = setup.plan(options);
        assert!(plan.uncommitted[0].changes.is_empty(), "{plan:?}");
        assert!(plan.lost.is_empty(), "{:?}", plan.lost);
        assert!(!format!("{:?}", plan.removal.discarded).contains("test-results"));
        let archive = setup.archive_with(options);
        assert!(archive.checkouts[0].kept.wip.is_none());
        assert!(archive.lost.is_empty());
    }
}

#[test]
fn a_test_folder_made_while_the_question_waits_is_kept() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("test-results/\n", &[]);
    let confirmed = setup.plan(ArchiveOptions::default());
    setup.put("test-results/trace.zip", "token");
    let outcome = setup
        .workspaces
        .archive(&setup.archives, confirmed)
        .unwrap();
    let ArchiveOutcome::Retired {
        archive,
        disposable,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert!(disposable.is_empty(), "{disposable:?}");
    assert_eq!(kept(&archive), ["app/test-results/trace.zip"]);
}

#[test]
fn a_folder_that_a_manifest_declares_while_the_question_waits_is_not_deleted() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("data/\n", &[]);
    setup.put("data/pg.db", "rows");
    let confirmed = setup.plan(ArchiveOptions::default());
    write(
        setup.checkout().join("mxv.toml"),
        "disposable = [\"data/\"]\n",
    );
    let refusal = outcome_refusal(&setup, confirmed);
    assert!(refusal.contains("SourceChanged"), "{refusal}");
    assert_eq!(setup.text("data/pg.db").as_deref(), Some("rows"));
}

#[test]
fn a_file_written_into_a_kept_path_during_the_archive_refuses_and_loses_nothing() {
    for step in ["state", "ignored", "before-move:app"] {
        let setup = setup(Kind::Clone);
        setup.create();
        setup.ignoring("data/\n", &["data/"]);
        setup.put("data/pg.db", "rows");
        let plan = setup.plan(yes());
        let late = setup.checkout().join("data/late.db");
        set_hook(move |at| {
            if at == step {
                write(&late, "late");
            }
            Ok(())
        });
        let refusal = outcome_refusal(&setup, plan);
        clear_hook();
        assert!(refusal.contains("data/late.db"), "{step}: {refusal}");
        assert_eq!(setup.text("data/pg.db").as_deref(), Some("rows"), "{step}");
        assert_eq!(setup.text("data/late.db").as_deref(), Some("late"));
        setup.archive_with(yes());
        setup.restore();
        assert_eq!(setup.text("data/late.db").as_deref(), Some("late"));
    }
}

#[test]
fn a_file_written_into_a_deleted_test_folder_during_the_archive_is_named() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("test-results/\n", &[]);
    setup.put("test-results/trace.zip", "token");
    let plan = setup.plan(yes());
    let late = setup.checkout().join("test-results/late.zip");
    set_hook(move |at| {
        if at == "before-move:app" {
            write(&late, "late");
        }
        Ok(())
    });
    let outcome = setup.workspaces.archive(&setup.archives, plan).unwrap();
    clear_hook();
    let ArchiveOutcome::Retired { late, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(late, ["app: test-results/late.zip"]);
}

#[test]
fn an_archive_with_a_kept_path_and_test_output_killed_before_the_move_finishes_on_a_rerun() {
    killed_archives_finish_on_a_rerun(&STEPS_BEFORE);
}

#[test]
fn an_archive_with_a_kept_path_and_test_output_killed_after_the_move_finishes_on_a_rerun() {
    killed_archives_finish_on_a_rerun(&STEPS_AFTER);
}

/// Kills an archive that deletes test output and keeps a declared path at
/// each of `steps`, and checks that the same archive then finishes.
fn killed_archives_finish_on_a_rerun(steps: &[&'static str]) {
    for &step in steps {
        let setup = setup(Kind::Clone);
        setup.create();
        setup.ignoring("data/\ntest-results/\n", &["data/", "test-results/"]);
        setup.put("data/pg.db", "rows");
        setup.put("test-results/trace.zip", "token");
        let plan = setup.plan(yes());
        set_hook(move |at| {
            assert_ne!(at, step, "killed at {step}");
            Ok(())
        });
        let killed = catch_unwind(AssertUnwindSafe(|| {
            drop(setup.workspaces.archive(&setup.archives, plan));
        }));
        clear_hook();
        assert!(killed.is_err(), "{step}: the run was not killed");
        match setup.planned(yes()) {
            ArchivePlanned::Ready(plan) => {
                let outcome = setup.workspaces.archive(&setup.archives, *plan).unwrap();
                let ArchiveOutcome::Retired { mut archive, .. } = outcome else {
                    panic!("{step}: {outcome:?}");
                };
                setup
                    .workspaces
                    .finish_archive(&setup.archives, &mut archive)
                    .unwrap();
            }
            ArchivePlanned::Finish(mut archive) => {
                assert_eq!(step, "removed");
                setup
                    .workspaces
                    .finish_archive(&setup.archives, &mut archive)
                    .unwrap();
            }
            planned @ (ArchivePlanned::Unchanged(_) | ArchivePlanned::Refused(_)) => {
                panic!("{step}: {planned:?}")
            }
        }
        assert!(!setup.root.join("triage").exists(), "{step}");
        assert_eq!(kept(&setup.record().unwrap()), ["app/data/pg.db"], "{step}");
        setup.restore();
        assert_eq!(setup.text("data/pg.db").as_deref(), Some("rows"), "{step}");
        assert!(!setup.checkout().join("test-results").exists(), "{step}");
    }
}

#[test]
fn a_record_over_the_limit_names_the_directory_with_the_most_files() {
    let setup = setup(Kind::Clone);
    setup.create();
    setup.ignoring("deps/\n.env\n", &[]);
    setup.put(".env", "KEY=1\n");
    fs::create_dir_all(setup.root.join("triage/notes")).unwrap();
    write(setup.root.join("triage/notes/one.md"), "one");
    for index in 0..6_000 {
        setup.put(&format!("deps/{}/file-{index:05}", index % 7), "x");
    }
    let refusal = setup.refusal(yes());
    let ArchiveRefusal::RecordTooLarge { largest, .. } = &refusal else {
        panic!("{refusal:?}");
    };
    assert_eq!(largest.as_deref(), Some("app/deps/"));
}

#[test]
fn a_record_over_the_limit_from_the_workspaces_own_directory_names_the_directory_there() {
    let setup = setup(Kind::Clone);
    setup.create();
    fs::create_dir_all(setup.root.join("triage/many/deep")).unwrap();
    for index in 0..12_000 {
        write(
            setup
                .root
                .join(format!("triage/many/deep/file-{index:05}.txt")),
            "x",
        );
    }
    let refusal = setup.refusal(yes());
    let ArchiveRefusal::RecordTooLarge { largest, .. } = &refusal else {
        panic!("{refusal:?}");
    };
    assert_eq!(largest.as_deref(), Some("many/"));
}

/// Returns `text`, the `AGENTS.md` that this release writes for `triage`, as
/// releases up to 0.17.0 wrote it: `mxv remove` was its only way to finish.
fn with_remove_alone(text: &str, kind: Kind) -> String {
    let start = text.find("- `mxv archive -w triage --yes`").unwrap();
    let end = text.find("- Run a build or test suite").unwrap();
    let refuses = match kind {
        Kind::Worktree => {
            "It refuses while a checkout has uncommitted\n  changes, untracked files, ignored files such as `.env`, or commits\n  that no branch holds. `--force` discards the files and keeps unmerged\n  branches; `--delete-unmerged` deletes unmerged commits."
        }
        Kind::Clone => {
            "It refuses while a checkout has uncommitted\n  changes, untracked files, ignored files such as `.env`, stashes, or\n  commits that `origin` does not hold. `--force` discards the files and\n  stashes; `--delete-unmerged` deletes unpushed commits."
        }
    };
    format!(
        "{}- `mxv remove triage` removes the checkouts, their branches when they are\n  merged, and the record. {refuses}\n{}",
        &text[..start],
        &text[end..]
    )
}

#[test]
fn an_agents_file_that_named_remove_alone_is_mxvs_own() {
    for kind in [Kind::Worktree, Kind::Clone] {
        // The releases also wrote another `mxv cd` command, which a build
        // after 0.17.0 had already replaced.
        for first_cd in [false, true] {
            let setup = setup(kind);
            setup.create();
            let agents = setup.root.join("triage/AGENTS.md");
            let now = fs::read_to_string(&agents).unwrap();
            assert!(now.contains("`mxv archive -w triage --yes`"), "{now}");
            let mut old = with_remove_alone(&now, kind);
            if first_cd {
                old = old.replace(
                    "`mxv cd triage && cd \"$(mxv cd triage)\"`",
                    "`cd \"$(mxv cd triage)\"`",
                );
            }
            assert_ne!(old, now);
            write(&agents, &old);
            let archive = setup.archive();
            assert!(archive.root.is_empty(), "{:?}", archive.root);
            setup.restore();
            assert_eq!(fs::read_to_string(&agents).unwrap(), now);
        }
    }
}

#[test]
fn an_edit_of_an_agents_file_that_named_remove_alone_is_the_persons() {
    let setup = setup(Kind::Clone);
    setup.create();
    let agents = setup.root.join("triage/AGENTS.md");
    let now = fs::read_to_string(&agents).unwrap();
    let text = with_remove_alone(&now, Kind::Clone) + "\nMY NOTES\n";
    write(&agents, &text);
    let archive = setup.archive();
    assert!(archive.root.iter().any(|entry| entry.path == "AGENTS.md"));
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), text);
}
