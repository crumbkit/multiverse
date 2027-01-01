//! End-to-end tests of `mxv archive` of a workspace whose name a finished
//! archive of an earlier workspace holds.

use super::*;

/// The code of an archive whose name another archive holds.
const NAME_TAKEN: &str = "mxv::archive::name_taken";

/// Makes the workspace `triage` again.
fn made_again(setup: &Setup) {
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
}

/// Archives a workspace that holds work of its own, makes the workspace
/// again with other work, and returns both commits, the earlier first.
fn reused(setup: &Setup) -> [String; 2] {
    let earlier = setup.commit_locally();
    write(&setup.workspace().join("notes.md"), "earlier\n");
    write(&setup.checkout().join("draft.md"), "earlier\n");
    setup.archive();
    made_again(setup);
    let newer = setup.commit_locally_again();
    write(&setup.workspace().join("notes.md"), "newer\n");
    write(&setup.checkout().join("draft.md"), "newer\n");
    [earlier, newer]
}

/// Returns the dated name that the archive `triage` takes, with `suffix`.
fn dated(setup: &Setup, suffix: &str) -> String {
    let record = fs::read_to_string(setup.archive_record("triage")).unwrap();
    let record: Value = serde_json::from_str(&record).unwrap();
    let days = i64::try_from(record["time"].as_u64().unwrap() / 86_400).unwrap();
    let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
    format!("triage-{year:04}-{month:02}-{day:02}{suffix}")
}

/// Returns what `mxv` with `args` printed on both streams.
fn printed(setup: &Setup, args: &[&str]) -> String {
    let output = setup.command(&setup.root()).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Restores the archive `name` and checks that it brings back `commit` and
/// the files that hold `text`.
fn assert_restores(setup: &Setup, name: &str, commit: &str, text: &str) {
    let (exit, document) = setup.run(&["restore", name, "--yes"]);
    assert_eq!(exit, 0, "{name}: {document}");
    let workspace = setup.root().join("mxv").join(name);
    let checkout = workspace.join("app");
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]).trim(), commit);
    for file in [workspace.join("notes.md"), checkout.join("draft.md")] {
        assert_eq!(fs::read_to_string(&file).unwrap(), text, "{file:?}");
    }
}

#[test]
fn archiving_a_reused_name_moves_the_older_archive_to_a_dated_name_and_both_restore() {
    let setup = Setup::new();
    let [earlier, newer] = reused(&setup);
    let to = dated(&setup, "");

    let document = setup.archive();

    assert_eq!(document["data"]["state"], "done", "{document}");
    assert_eq!(
        document["data"]["earlier_archive"],
        to.as_str(),
        "{document}"
    );
    let (exit, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["total"], 2, "{listed}");
    assert_restores(&setup, "triage", &newer, "newer\n");
    assert_restores(&setup, &to, &earlier, "earlier\n");
}

#[test]
fn the_result_of_an_archive_says_the_name_that_the_earlier_archive_has_now() {
    let setup = Setup::new();
    reused(&setup);
    let to = dated(&setup, "");
    let shown = printed(&setup, &["archive", "-w", "triage", "--yes"]);
    assert!(
        shown.contains(&format!("The earlier archive of triage is now {to}.\n")),
        "{shown}"
    );
    // The third archive of one day finds the first dated name taken.
    made_again(&setup);
    let next = dated(&setup, "-2");
    let shown = printed(&setup, &["archive", "-w", "triage", "--yes"]);
    assert!(
        shown.contains(&format!("The earlier archive of triage is now {next}.\n")),
        "{shown}"
    );
    let (exit, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["total"], 3, "{listed}");
}

#[test]
fn an_archive_of_a_name_that_was_never_used_names_no_earlier_archive() {
    let setup = Setup::new();
    let shown = printed(&setup, &["archive", "-w", "triage", "--yes", "--dry-run"]);
    assert!(!shown.contains("earlier archive"), "{shown}");
    let document = setup.archive();
    assert!(document["data"]["earlier_archive"].is_null(), "{document}");
}

#[test]
fn a_dry_run_names_the_move_and_makes_none() {
    let setup = Setup::new();
    reused(&setup);
    let to = dated(&setup, "");
    let before = fs::read(setup.archive_record("triage")).unwrap();
    for flags in [&["--yes"][..], &[][..]] {
        let args = [&["archive", "-w", "triage", "--dry-run"], flags].concat();
        let shown = printed(&setup, &args);
        assert!(
            shown.contains(&format!(
                "mxv would give the earlier archive of triage the name {to}.\n"
            )),
            "{shown}"
        );
        let (exit, document) = setup.run(&args);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(
            document["data"]["earlier_archive"],
            to.as_str(),
            "{document}"
        );
    }
    assert_eq!(fs::read(setup.archive_record("triage")).unwrap(), before);
    assert!(!setup.archive_record(&to).exists());
    assert!(setup.checkout().exists());
}

#[test]
fn the_question_of_an_archive_does_not_name_the_move() {
    let setup = Setup::new();
    reused(&setup);
    let to = dated(&setup, "");
    unasked::install_hook(&setup);
    let prompted = Prompted::start(&setup, &[]);
    assert!(!prompted.question.contains(&to), "{}", prompted.question);
    assert!(!prompted.question.contains("earlier archive"));
    let shown = prompted.answer("n");
    assert!(!setup.archive_record(&to).exists(), "{shown}");
    assert!(setup.archive_record("triage").exists(), "{shown}");
}

#[test]
fn a_workspace_that_a_restore_rebuilt_does_not_move_its_archive() {
    let setup = Setup::new();
    let record = setup.stop_restore_before_its_deletion();
    let before = fs::read(&record).unwrap();
    for gone in [false, true] {
        if gone {
            fs::remove_dir_all(setup.checkout()).unwrap();
        }
        let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], NAME_TAKEN, "{document}");
        let step = document["recovery"].to_string();
        assert!(step.contains("mxv restore triage"), "{step}");
        assert_eq!(fs::read(&record).unwrap(), before);
        assert!(!setup.archive_record(&dated(&setup, "")).exists());
    }
}

#[test]
fn an_earlier_archive_without_a_stable_id_does_not_move() {
    let setup = Setup::new();
    reused(&setup);
    let path = setup.archive_record("triage");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("workspace_id");
    let record = serde_json::to_string_pretty(&record).unwrap();
    write(&path, &record);

    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], NAME_TAKEN, "{document}");
    assert_eq!(fs::read_to_string(&path).unwrap(), record);
}

#[test]
fn an_archive_that_refuses_after_the_move_says_what_the_earlier_archive_is_called_now() {
    let setup = Setup::new();
    let [earlier, _] = reused(&setup);
    let to = dated(&setup, "");
    unasked::install_hook(&setup);
    let prompted = Prompted::start(&setup, &[]);
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts a process outside mxv whose working directory is in the workspace"
    )]
    let mut outsider = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(setup.checkout())
        .spawn()
        .unwrap();
    let shown = prompted.answer("y");
    outsider.kill().unwrap();
    outsider.wait().unwrap();
    assert!(shown.contains("mxv::archive::in_use"), "{shown}");
    assert!(
        shown.contains(&format!(
            "warning: the earlier archive of triage is now {to}."
        )),
        "{shown}"
    );
    assert!(setup.checkout().is_dir(), "{shown}");
    assert_restores(&setup, &to, &earlier, "earlier\n");
}

#[test]
fn the_removal_of_either_half_of_a_stopped_move_refuses_and_names_the_repair() {
    let setup = Setup::new();
    let [earlier, _] = reused(&setup);
    let to = setup.plant_dated_copy();
    let pins = || {
        let (pin, commit) = setup.first_pin();
        assert_eq!(commit.as_deref(), Some(earlier.as_str()), "{pin}");
    };
    for name in ["triage", to.as_str()] {
        for flags in [&["--dry-run"][..], &["--yes"][..], &[][..]] {
            let args = [&["remove", "--archived", name], flags].concat();
            let (exit, document) = setup.run(&args);
            assert_eq!(exit, 1, "{args:?}: {document}");
            assert_eq!(
                document["code"], "mxv::archive::rename_unfinished",
                "{args:?}: {document}"
            );
            let step = document["recovery"].to_string();
            assert!(step.contains(&format!("mxv repair {name}")), "{step}");
            pins();
        }
    }
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    setup.archive();
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_restores(&setup, &to, &earlier, "earlier\n");
}
