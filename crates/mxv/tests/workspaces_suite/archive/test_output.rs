//! End-to-end tests of what `mxv archive` does with browser-test output and
//! with the other paths that only a repository's `mxv.toml` declares
//! disposable.

use super::*;

/// The names of the folders of browser-test output.
pub(super) const NAMES: [&str; 3] = ["test-results", "playwright-report", "blob-report"];

/// Makes git ignore `rules` in the checkout of `setup`, and commits an
/// `mxv.toml` that declares `declared` disposable.
pub(super) fn ignoring(setup: &Setup, rules: &str, declared: &[&str]) {
    let checkout = setup.checkout();
    write(&checkout.join(".gitignore"), rules);
    let globs: Vec<String> = declared.iter().map(|glob| format!("{glob:?}")).collect();
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [{}]\n", globs.join(", ")),
    );
    git(&checkout, &["add", ".gitignore", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
}

/// Runs `mxv` with `args` at the root and returns the exit code and what it
/// printed on standard output.
pub(super) fn text(setup: &Setup, args: &[&str]) -> (i32, String) {
    let output = setup.command(&setup.root()).args(args).output().unwrap();
    (
        output.status.code().unwrap(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    )
}

/// Whether `printed` holds `before`, a size in brackets, and `after`. The
/// number is not compared, because a directory takes a block of its own on
/// Linux and none on a Mac.
fn names_with_size(printed: &str, before: &str, after: &str) -> bool {
    printed
        .split_once(&format!("{before} ("))
        .and_then(|(_, rest)| rest.split_once(" KiB)"))
        .is_some_and(|(size, rest)| size.parse::<f64>().is_ok() && rest.starts_with(after))
}

/// Returns the path of each disposable directory that `document` names, and
/// fails when one has no size.
pub(super) fn deleted(document: &Value) -> Vec<String> {
    document["data"]["disposable"]
        .as_array()
        .unwrap_or_else(|| panic!("{document}"))
        .iter()
        .map(|row| {
            assert!(row["bytes"].as_u64().unwrap() > 0, "{document}");
            format!(
                "{}/{}",
                row["folder"].as_str().unwrap(),
                row["path"].as_str().unwrap()
            )
        })
        .collect()
}

/// Returns each ignored file that `document` says the archive keeps.
pub(super) fn kept(document: &Value) -> Vec<String> {
    document["data"]["ignored"]
        .as_array()
        .unwrap_or_else(|| panic!("{document}"))
        .iter()
        .flat_map(|row| row["paths"].as_array().unwrap())
        .map(|path| path.as_str().unwrap().to_owned())
        .collect()
}

pub(super) fn restore(setup: &Setup) {
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn yes_deletes_each_browser_test_folder_names_it_with_its_size_and_restore_leaves_it_out() {
    for declared in [false, true] {
        let setup = Setup::new();
        let globs: Vec<String> = NAMES
            .iter()
            .flat_map(|name| [format!("{name}/"), format!("web/{name}/")])
            .collect();
        let globs: Vec<&str> = globs.iter().map(String::as_str).collect();
        ignoring(
            &setup,
            &format!(".env\n{}/\n", NAMES.join("/\n")),
            if declared { &globs } else { &[] },
        );
        for glob in &globs {
            write(&setup.checkout().join(glob).join("trace.zip"), "token");
        }
        write(&setup.checkout().join(".env"), "KEY=1\n");
        let (exit, planned) = text(&setup, &["archive", "-w", "triage", "--yes", "--dry-run"]);
        assert_eq!(exit, 0, "{planned}");
        let document = setup.archive();
        let mut named = deleted(&document);
        named.sort();
        let mut expected: Vec<String> = globs.iter().map(|glob| format!("app/{glob}")).collect();
        expected.sort();
        assert_eq!(named, expected, "declared: {declared}");
        for path in &expected {
            assert!(
                planned.contains(&format!("\"{path}\" (")),
                "{path}: {planned}"
            );
        }
        assert_eq!(kept(&document), ["app/.env"], "{document}");
        restore(&setup);
        for glob in &globs {
            assert!(!setup.checkout().join(glob).exists(), "{glob}");
        }
        assert_eq!(
            fs::read_to_string(setup.checkout().join(".env")).unwrap(),
            "KEY=1\n"
        );
    }
}

#[test]
fn the_text_of_an_archive_with_yes_names_the_deleted_folder_with_its_size() {
    let setup = Setup::new();
    ignoring(&setup, "test-results/\n", &[]);
    write(
        &setup.checkout().join("test-results/trace.zip"),
        "token of a session",
    );
    let (exit, printed) = text(&setup, &["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{printed}");
    assert!(
        names_with_size(
            &printed,
            "mxv deleted the disposable directory \"app/test-results/\"",
            "."
        ),
        "{printed}"
    );
    assert!(!printed.contains("With --yes"), "{printed}");
}

#[test]
fn yes_keeps_another_path_that_only_the_repository_manifest_declares_and_restore_writes_it_back() {
    let setup = Setup::new();
    setup.declare_manifest_disposable();
    let document = setup.archive();
    assert_eq!(kept(&document), ["app/cache-dir/data"], "{document}");
    assert!(deleted(&document).is_empty(), "{document}");
    assert_eq!(
        document["data"]["lost"],
        serde_json::json!([]),
        "{document}"
    );
    restore(&setup);
    assert_eq!(
        fs::read_to_string(setup.checkout().join("cache-dir/data")).unwrap(),
        "x\n"
    );
}

/// Returns `shown` without the terminal's line ends.
fn unwrapped(shown: &str) -> String {
    shown.replace(['\r', '\n'], "")
}

#[test]
fn the_question_names_and_counts_a_declared_test_folder_and_keeps_another() {
    let setup = Setup::new();
    ignoring(
        &setup,
        "test-results/\nplaywright-report/\n",
        &["test-results/"],
    );
    write(&setup.checkout().join("test-results/trace.zip"), "token");
    write(&setup.checkout().join("playwright-report/index.html"), "ok");
    // The declared folder alone asks nothing, and the hook's warning does.
    unasked::install_hook(&setup);
    let prompted = Prompted::start(&setup, &[]);
    let question = unwrapped(&prompted.question);
    let expected = format!(
        "Archive the workspace triage and delete \"{}\"?Deletes for good  \"app: test-results/\", which only the repository's mxv.toml declares disposableWarnings  ",
        setup.workspace().display()
    );
    assert!(question.contains(&expected), "{question}\n{expected}");
    let (_, rest) = question.split_once(&expected).unwrap();
    let (warning, ending) = rest.split_once("A yes ").unwrap();
    assert!(warning.contains("pre-push"), "{question}");
    let kept = "Keeps, and `mxv restore triage` puts back  each checkout's commit  1 ignored file of \"app\", in a private file that only you can read";
    assert!(warning.ends_with(kept), "{question}\n{kept}");
    let expected = "archives the workspace triage and deletes 1 path that only a mxv.toml declares disposable. Archive it? [y/N]";
    assert!(ending.contains(expected), "{question}\n{expected}");
    let shown = prompted.answer("y");
    assert!(!setup.workspace().exists(), "{shown}");
    restore(&setup);
    assert!(!setup.checkout().join("test-results").exists());
    assert_eq!(
        fs::read_to_string(setup.checkout().join("playwright-report/index.html")).unwrap(),
        "ok"
    );
}

#[test]
fn a_test_folder_made_while_the_question_waits_is_never_deleted() {
    let setup = Setup::new();
    ignoring(&setup, "test-results/\n", &[]);
    unasked::install_hook(&setup);
    let prompted = Prompted::start(&setup, &[]);
    write(&setup.checkout().join("test-results/trace.zip"), "token");
    let shown = prompted.answer("y");
    if !setup.workspace().exists() {
        restore(&setup);
    }
    assert_eq!(
        fs::read_to_string(setup.checkout().join("test-results/trace.zip")).unwrap(),
        "token",
        "{shown}"
    );
}

#[test]
fn a_test_folder_with_a_tracked_file_is_not_deleted_and_neither_is_one_that_git_does_not_ignore() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join("test-results/baseline.txt"), "tracked");
    git(&checkout, &["add", "test-results/baseline.txt"]);
    git(&checkout, &["commit", "--quiet", "-m", "Baseline"]);
    ignoring(&setup, "test-results/\n", &["test-results/"]);
    write(&checkout.join("test-results/trace.zip"), "mine");
    write(&checkout.join("blob-report/report.zip"), "untracked");
    let document = setup.archive();
    let named = deleted(&document);
    assert!(named.is_empty(), "{document}");
    restore(&setup);
    for (path, held) in [
        ("test-results/baseline.txt", "tracked"),
        ("test-results/trace.zip", "mine"),
        ("blob-report/report.zip", "untracked"),
    ] {
        assert_eq!(
            fs::read_to_string(checkout.join(path)).unwrap(),
            held,
            "{path}"
        );
    }
}

#[test]
fn a_test_folder_whose_files_alone_are_ignored_is_kept() {
    let setup = Setup::new();
    ignoring(&setup, "*.zip\n", &[]);
    write(&setup.checkout().join("test-results/trace.zip"), "mine");
    let document = setup.archive();
    assert!(deleted(&document).is_empty(), "{document}");
    assert_eq!(kept(&document), ["app/test-results/trace.zip"]);
}

#[test]
fn a_test_folder_that_holds_a_repository_refuses() {
    let setup = Setup::new();
    ignoring(&setup, "test-results/\n", &["test-results/"]);
    let nested = setup.checkout().join("test-results/fixture");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unkeepable", "{document}");
    assert!(document.to_string().contains("test-results"), "{document}");
    assert!(nested.join(".git").is_dir());
}

#[test]
fn a_link_named_like_a_test_folder_is_kept_and_its_target_is_never_deleted() {
    let setup = Setup::new();
    ignoring(&setup, "test-results\n", &["test-results/"]);
    let target = setup.root().join("elsewhere");
    write(&target.join("mine.txt"), "mine");
    std::os::unix::fs::symlink(&target, setup.checkout().join("test-results")).unwrap();
    let document = setup.archive();
    assert!(deleted(&document).is_empty(), "{document}");
    assert_eq!(kept(&document), ["app/test-results"], "{document}");
    assert_eq!(fs::read_to_string(target.join("mine.txt")).unwrap(), "mine");
    restore(&setup);
    assert_eq!(
        fs::read_link(setup.checkout().join("test-results")).unwrap(),
        target
    );
}

#[test]
fn a_deleted_test_folder_is_not_reported_as_uncommitted_work_or_as_lost() {
    for force in [false, true] {
        let setup = Setup::new();
        ignoring(
            &setup,
            "test-results/\ncache-dir/\n",
            &["test-results/", "cache-dir/"],
        );
        write(&setup.checkout().join("test-results/trace.zip"), "token");
        write(&setup.checkout().join("cache-dir/data"), "x\n");
        let mut args = vec!["archive", "-w", "triage", "--yes"];
        if force {
            args.push("--force");
        }
        let (exit, document) = setup.run(&args);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(
            document["data"]["kept"],
            serde_json::json!([]),
            "{document}"
        );
        let lost = document["data"]["lost"].to_string();
        assert!(!lost.contains("test-results"), "{document}");
        assert_eq!(lost.contains("cache-dir"), force, "{document}");
        let named = deleted(&document);
        assert!(named.contains(&"app/test-results/".to_owned()), "{named:?}");
        assert_eq!(
            named.contains(&"app/cache-dir/".to_owned()),
            force,
            "{named:?}"
        );
    }
}

#[test]
fn a_dry_run_with_yes_shows_what_yes_does_and_one_without_names_the_difference() {
    let setup = Setup::new();
    ignoring(&setup, "test-results/\ndata/\n", &["data/"]);
    write(&setup.checkout().join("test-results/trace.zip"), "token");
    write(&setup.checkout().join("data/pg.db"), "rows");

    let without = ["archive", "-w", "triage", "--dry-run"];
    let (exit, printed) = text(&setup, &without);
    assert_eq!(exit, 0, "{printed}");
    assert!(
        names_with_size(
            &printed,
            "mxv would delete the disposable directory \"app/data/\"",
            "."
        ),
        "{printed}"
    );
    assert!(
        names_with_size(
            &printed,
            "With --yes, mxv would delete the browser-test output \"app/test-results/\"",
            ", and restore would not bring it back."
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "With --yes, mxv would keep \"app/data/\" in the archive in place of deleting it."
        ),
        "{printed}"
    );
    let (_, document) = setup.run(&without);
    assert_eq!(deleted(&document), ["app/data/"]);
    assert_eq!(kept(&document), ["app/test-results/trace.zip"]);
    let with_yes = &document["data"]["with_yes"];
    assert_eq!(with_yes["deletes"][0]["path"], "test-results/");
    assert_eq!(with_yes["deletes"][0]["folder"], "app");
    assert_eq!(with_yes["keeps"], serde_json::json!(["app/data/"]));
    assert_eq!(with_yes["refuses"], Value::Null);

    let with = ["archive", "-w", "triage", "--yes", "--dry-run"];
    let (exit, printed) = text(&setup, &with);
    assert_eq!(exit, 0, "{printed}");
    assert!(!printed.contains("With --yes"), "{printed}");
    let (_, document) = setup.run(&with);
    assert_eq!(deleted(&document), ["app/test-results/"]);
    assert_eq!(kept(&document), ["app/data/pg.db"]);
    assert_eq!(document["data"]["with_yes"], Value::Null);
    let done = setup.archive();
    assert_eq!(deleted(&done), deleted(&document));
    assert_eq!(kept(&done), kept(&document));
}

#[test]
fn a_dry_run_without_yes_names_no_difference_when_there_is_none() {
    let setup = Setup::new();
    setup.ignore_env();
    write(&setup.checkout().join("target/debug/app"), "built");
    let args = ["archive", "-w", "triage", "--dry-run"];
    let (exit, document) = setup.run(&args);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["with_yes"], Value::Null, "{document}");
    assert!(!text(&setup, &args).1.contains("With --yes"));
    setup.declare_manifest_disposable();
    let forced = ["archive", "-w", "triage", "--dry-run", "--force"];
    let (exit, document) = setup.run(&forced);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["with_yes"], Value::Null, "{document}");
}

#[test]
fn a_dry_run_without_yes_says_when_an_archive_with_yes_would_refuse() {
    let setup = Setup::new();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "archive_max_file = \"4B\"\n",
    );
    ignoring(&setup, "data/\n", &["data/"]);
    write(&setup.checkout().join("data/pg.db"), "many rows");
    let args = ["archive", "-w", "triage", "--dry-run"];
    let (exit, printed) = text(&setup, &args);
    assert_eq!(exit, 0, "{printed}");
    assert!(
        printed.contains("With --yes, mxv would refuse: "),
        "{printed}"
    );
    assert!(printed.contains("data/pg.db"), "{printed}");
    assert!(!printed.contains("With --yes, mxv would keep"), "{printed}");
    let (_, document) = setup.run(&args);
    assert!(
        document["data"]["with_yes"]["refuses"]
            .as_str()
            .unwrap()
            .contains("data/pg.db"),
        "{document}"
    );
}

#[test]
fn yes_refuses_a_kept_path_with_a_file_over_the_limit_and_names_it() {
    let setup = Setup::new();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "archive_max_file = \"4B\"\n",
    );
    ignoring(
        &setup,
        "test-results/\ndata/\n",
        &["test-results/", "data/"],
    );
    write(
        &setup.checkout().join("test-results/video.webm"),
        "far over the limit",
    );
    write(&setup.checkout().join("data/pg.db"), "many rows");
    let args = ["archive", "-w", "triage", "--yes"];
    let (exit, document) = setup.run(&args);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unkeepable", "{document}");
    let items = document["fields"]["items"].to_string();
    assert!(items.contains("data/pg.db"), "{document}");
    assert!(!items.contains("video.webm"), "{document}");
    assert!(setup.checkout().join("test-results/video.webm").is_file());
    fs::remove_file(setup.checkout().join("data/pg.db")).unwrap();
    let document = setup.archive();
    assert_eq!(deleted(&document), ["app/test-results/"]);
}

#[test]
fn an_archive_of_test_output_from_a_shell_in_the_workspace_takes_one_command() {
    let setup = Setup::new();
    ignoring(&setup, "test-results/\n", &["test-results/"]);
    write(&setup.checkout().join("test-results/report.html"), "ok");
    write(&setup.checkout().join("notes.txt"), "keep me\n");
    let (exit, printed) = setup.sh("mxv archive -w triage --yes");
    assert_eq!(exit, 0, "{printed}");
    assert!(!setup.workspace().exists(), "{printed}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    restore(&setup);
    assert_eq!(
        fs::read_to_string(setup.checkout().join("notes.txt")).unwrap(),
        "keep me\n"
    );
}

#[test]
fn no_refusal_of_an_archive_names_a_clean_of_the_declared_paths() {
    let setup = Setup::new();
    setup.declare_manifest_disposable();
    let nested = setup.checkout().join("cache-dir/fixture");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert!(!document.to_string().contains("mxv clean"), "{document}");
}
