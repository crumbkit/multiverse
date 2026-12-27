use std::fs;
use std::path::Path;

use super::{ignores_folders, rules, tracks_in_any_case};
use crate::git::with_env;
use crate::testing::{fixture, git, own_path, write};

/// Returns whether git ignores each of `folders` in `checkout`, or `None` when
/// it gives no answer.
fn ask(checkout: &Path, folders: &[&str]) -> Option<Vec<bool>> {
    let folders: Vec<String> = folders.iter().map(|&folder| folder.to_owned()).collect();
    ignores_folders(checkout, &own_path(), &folders).ok()
}

#[test]
fn a_folder_counts_as_ignored_before_it_exists_and_not_when_it_holds_a_tracked_file() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    write(checkout.join(".gitignore"), "target/\nbuild/\n!keep/\n");
    fs::create_dir(checkout.join("build")).unwrap();
    write(checkout.join("build/release.sh"), "tracked\n");
    git(checkout, &["add", "--force", "build/release.sh"]);

    assert_eq!(
        ask(checkout, &["target", "web/target", "build", "src", "keep"]),
        Some(vec![true, true, false, false, false])
    );
}

#[test]
fn the_exclude_file_of_the_checkout_counts() {
    let fixture = fixture();
    write(fixture.clone.join(".git/info/exclude"), "target/\n");

    assert_eq!(ask(&fixture.clone, &["target"]), Some(vec![true]));
}

#[test]
fn the_callers_environment_cannot_make_a_folder_ignored() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    let home = tempfile::tempdir().unwrap();
    let at = |path: &str| home.path().join(path).display().to_string();
    write(home.path().join("rules"), "target/\n");
    write(
        home.path().join(".gitconfig"),
        format!("[core]\n\texcludesFile = {}\n", at("rules")),
    );
    fs::create_dir_all(home.path().join(".config/git")).unwrap();
    write(home.path().join(".config/git/ignore"), "target/\n");
    // Another repository, whose rules ignore the folder.
    fs::create_dir(home.path().join("other")).unwrap();
    git(&home.path().join("other"), &["init", "--quiet"]);
    write(home.path().join("other/.git/info/exclude"), "target/\n");
    let rules = at("rules");
    let other = at("other/.git");
    let config = at(".gitconfig");
    let parameters = format!("'core.excludesFile={rules}'");

    for variables in [
        vec![("GIT_CONFIG_GLOBAL", config.as_str())],
        vec![("GIT_CONFIG_SYSTEM", config.as_str())],
        vec![
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.excludesFile"),
            ("GIT_CONFIG_VALUE_0", rules.as_str()),
        ],
        vec![("GIT_CONFIG_PARAMETERS", parameters.as_str())],
        vec![("GIT_DIR", other.as_str())],
        vec![("GIT_COMMON_DIR", other.as_str())],
        vec![("GIT_INDEX_FILE", "/dev/null")],
    ] {
        let found = with_env(&variables, || ask(checkout, &["target"]));
        assert_eq!(found, Some(vec![false]), "{variables:?}");
    }
    // `HOME` reaches git, and names no rules.
    let mut environment = own_path();
    environment.insert("HOME".to_owned(), home.path().display().to_string());
    let found = ignores_folders(checkout, &environment, &["target".to_owned()]).unwrap();
    assert_eq!(found, [false]);
}

#[test]
fn an_index_that_the_caller_names_does_not_hide_a_tracked_file() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    write(checkout.join(".gitignore"), "build/\n");
    fs::create_dir(checkout.join("build")).unwrap();
    write(checkout.join("build/release.sh"), "tracked\n");
    git(checkout, &["add", "--force", "build/release.sh"]);
    let none = fixture.dir.path().join("no-index").display().to_string();

    let found = with_env(&[("GIT_INDEX_FILE", none.as_str())], || {
        ask(checkout, &["build"])
    });

    assert_eq!(found, Some(vec![false]));
}

#[test]
fn the_config_of_the_repository_changes_no_answer_and_runs_no_program() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    let dir = fixture.dir.path();
    let ran = dir.join("ran");
    let program = dir.join("program");
    write(&program, format!("#!/bin/sh\n: > '{}'\n", ran.display()));
    fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    write(dir.join("rules"), "target/\n");
    let elsewhere = dir.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    write(elsewhere.join(".gitignore"), "target/\n");
    let program = program.display().to_string();
    for (key, value) in [
        ("core.excludesFile", dir.join("rules").display().to_string()),
        ("core.worktree", elsewhere.display().to_string()),
        ("core.fsmonitor", program.clone()),
        ("core.pager", program.clone()),
        ("pager.check-ignore", program.clone()),
        ("alias.check-ignore", format!("!{program}")),
        ("core.ignoreCase", "true".to_owned()),
    ] {
        git(checkout, &["config", key, &value]);
    }
    write(checkout.join(".gitignore"), "BUILD/\n");

    assert_eq!(
        ask(checkout, &["target", "build"]),
        Some(vec![false, false])
    );
    assert!(!ran.exists(), "git ran a program");
}

#[test]
fn a_folder_without_a_repository_of_its_own_gets_no_answer_from_the_one_around_it() {
    let fixture = fixture();
    let inner = fixture.clone.join("inner");
    fs::create_dir(&inner).unwrap();
    write(fixture.clone.join(".gitignore"), "target/\n");
    write(inner.join(".gitignore"), "target/\n");

    assert_eq!(ask(&inner, &["target"]), None);
}

#[test]
fn a_link_and_a_folder_behind_one_get_no_answer() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    write(checkout.join(".gitignore"), "target\ntarget/\n");
    fs::create_dir(checkout.join(".claude")).unwrap();
    std::os::unix::fs::symlink(".claude", checkout.join("target")).unwrap();

    assert_eq!(ask(checkout, &["target"]), None);
    assert_eq!(ask(checkout, &["target/debug"]), None);
}

#[test]
fn a_name_that_git_could_read_as_a_pattern_is_a_name() {
    let fixture = fixture();
    write(fixture.clone.join(".gitignore"), "target/\n");

    assert_eq!(
        ask(&fixture.clone, &[":(top)target", "*", "a b/target"]),
        Some(vec![false, false, true])
    );
}

/// Returns a clone of the repository of `fixture`, whose `.gitignore` names
/// `target/`, made with `options`. The index of the clone holds the file and its
/// checkout does not, as in a sparse checkout, so git reads the rules from the
/// object.
fn without_its_rules(fixture: &crate::testing::Fixture, options: &[&str]) -> std::path::PathBuf {
    let source = &fixture.clone;
    write(source.join(".gitignore"), "target/\n");
    git(source, &["add", ".gitignore"]);
    git(source, &["commit", "--quiet", "-m", "Ignore"]);
    git(source, &["config", "uploadpack.allowFilter", "true"]);
    let root = source.parent().unwrap();
    let url = format!("file://{}", source.display());
    let mut args = vec!["clone", "--quiet", "--no-checkout"];
    args.extend(options);
    args.extend([url.as_str(), "other"]);
    git(root, &args);
    let clone = root.join("other");
    git(&clone, &["read-tree", "HEAD"]);
    git(&clone, &["update-index", "--skip-worktree", ".gitignore"]);
    clone
}

#[test]
fn git_fetches_no_missing_object_with_the_program_that_the_repository_names() {
    let fixture = fixture();
    let clone = without_its_rules(&fixture, &["--filter=blob:none"]);
    let ran = clone.join("ran");
    let program = clone.join("program");
    write(&program, format!("#!/bin/sh\n: > '{}'\n", ran.display()));
    fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let program = program.display().to_string();
    git(&clone, &["config", "remote.origin.uploadpack", &program]);

    let found = ask(&clone, &["target"]);

    assert!(!ran.exists(), "git ran a program");
    assert_ne!(found, Some(vec![true]));
}

#[test]
fn a_replacement_of_an_object_changes_no_answer() {
    let fixture = fixture();
    let clone = without_its_rules(&fixture, &[]);
    assert_eq!(ask(&clone, &["target", "src"]), Some(vec![true, false]));
    let rules = git(&clone, &["rev-parse", "HEAD:.gitignore"]);
    write(clone.join("rules"), "src/\n");
    let other = git(&clone, &["hash-object", "-w", "rules"]);
    git(&clone, &["replace", rules.trim(), other.trim()]);

    assert_eq!(ask(&clone, &["target", "src"]), Some(vec![true, false]));
}

#[test]
fn the_index_names_a_tracked_file_in_any_letter_case_and_reads_no_pattern() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    write(checkout.join("file"), "tracked\n");
    let object = git(checkout, &["hash-object", "-w", "file"]);
    for path in ["Web/Build/run.sh", "x*/dist/a"] {
        let entry = format!("100644,{},{path}", object.trim());
        git(checkout, &["update-index", "--add", "--cacheinfo", &entry]);
    }
    let tracks = |path: &str| {
        let paths = ["nothing".to_owned(), path.to_owned()];
        tracks_in_any_case(checkout, &own_path(), &paths).unwrap()
    };

    for path in ["web/build", "WEB", "web/build/RUN.sh", "x*/dist"] {
        assert!(tracks(path), "{path}");
    }
    for path in ["build", "web/buil", "web/build/out", "xy/dist", "*"] {
        assert!(!tracks(path), "{path}");
    }
    let inner = checkout.join("inner");
    fs::create_dir(&inner).unwrap();
    assert!(tracks_in_any_case(&inner, &own_path(), &["build".to_owned()]).is_err());
}

#[test]
fn an_answer_of_another_form_is_no_answer() {
    let asked = ["./target/".to_owned(), "./src/".to_owned()];
    let whole = ".gitignore\x001\0target/\0./target/\0\0\0\0./src/\0";
    assert_eq!(rules(whole, &asked), Some(vec![true, false]));

    for printed in [
        "",
        "\0",
        ".gitignore\x001\0target/\0./target/\0",
        "\0\0\0./src/\0.gitignore\x001\0target/\0./target/\0",
        ".gitignore\x001\0target/\0./target/\0\0\0\0./src/\0more\0",
        ".gitignore\x001\0target/\0./target/\0\0\0\0./src/",
    ] {
        assert_eq!(rules(printed, &asked), None, "{printed:?}");
    }
    let one = &asked[..1];
    let negated = ".gitignore\x001\0!target/\0./target/\0";
    assert_eq!(rules(negated, one), Some(vec![false]));
}
