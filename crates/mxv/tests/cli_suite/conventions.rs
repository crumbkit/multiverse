//! Structural CLI and skill checks for `mxv`, plus the test-isolation guard.

use clap::CommandFactory as _;
use mxv::{Cli, TOOL};

#[test]
fn cli_declarations_match_the_command_tree() {
    crumbkit_test::check_cli(&Cli::command(), &TOOL);
}

/// The words by which a test file names the shared variables of each run
/// of mxv: `GIT_ENV` of `support/git.rs`, or `fixture` (`support/fixture.rs`).
const SHARED_ENV_WORDS: &[&str] = &["GIT_ENV", "crate::fixture"];

/// What each run of mxv in a test must carry, as the support files spell it:
/// the variable that keeps saved secrets off the login Keychain, and a
/// deadband socket that no daemon listens on.
const SHARED_ENV_PAIRS: &[&str] = &[
    "(\"MXV_TEST_KEYCHAIN\", \"1\")",
    "(\"DEADBAND_SOCKET\", \"/nonexistent/deadband.sock\")",
];

/// Collects every `.rs` test file under `dir`, skipping `support/`, `fixtures/`,
/// `golden/`, and `quoted/`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the source files of mxv's tests, which no store module holds"
)]
fn collect_test_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if matches!(name, "support" | "fixtures" | "golden" | "quoted") {
                continue;
            }
            collect_test_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the source files of mxv's tests, which no store module holds"
)]
fn every_test_file_that_runs_mxv_takes_the_shared_variables_that_keep_it_off_the_login_keychain_and_the_real_deadband()
 {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for support in ["support/git.rs", "support/fixture.rs"] {
        let text = std::fs::read_to_string(tests.join(support)).unwrap();
        for pair in SHARED_ENV_PAIRS {
            assert!(text.contains(pair), "{support} no longer sets {pair}");
        }
    }
    let mut files = Vec::new();
    collect_test_files(&tests, &mut files);
    let mut missing = Vec::new();
    for path in files {
        let rel = path.strip_prefix(&tests).unwrap();
        let rel_display = rel.to_string_lossy();
        if rel_display == "cli_suite/conventions.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // A command or test that sets or unsets the Keychain variable by hand
        // would bypass the shared environment helpers or mutate the process
        // environment of a shared test binary.
        let manual_keychain = [
            ".env(\"MXV_TEST_KEYCHAIN\"",
            ".env_remove(\"MXV_TEST_KEYCHAIN\"",
            "set_var(\"MXV_TEST_KEYCHAIN\"",
            "remove_var(\"MXV_TEST_KEYCHAIN\"",
            "(\"MXV_TEST_KEYCHAIN\",",
        ];
        if manual_keychain.iter().any(|needle| text.contains(needle)) {
            missing.push(format!(
                "{rel_display} sets or unsets MXV_TEST_KEYCHAIN itself in place of GIT_ENV"
            ));
        }
        if !text.contains("CARGO_BIN_EXE_mxv") {
            continue;
        }
        // Determine the integration-test crate root for this file: either the
        // file itself (for a top-level test binary) or `<suite>.rs` for a file
        // under `<suite>/...`.
        let mut components = rel.components();
        let first = components.next().unwrap().as_os_str();
        let root_path = if components.next().is_none() {
            path.clone()
        } else {
            tests.join(format!("{}.rs", first.to_string_lossy()))
        };
        let root_text = std::fs::read_to_string(&root_path).unwrap();
        if !root_text.contains("#[path = \"support/git.rs\"]") {
            missing.push(format!(
                "{rel_display}'s crate root ({}) does not mount support/git.rs",
                root_path.strip_prefix(&tests).unwrap().display()
            ));
        }
        // A nested submodule (such as `workspaces_suite/clean_all/matches_its_run.rs`)
        // may inherit the shared variables through its parent module (`clean_all.rs`).
        let parent_uses_shared = path
            .parent()
            .filter(|parent| *parent != tests)
            .and_then(|parent| parent.file_name())
            .and_then(|dir_name| {
                let sibling = path
                    .parent()?
                    .parent()?
                    .join(format!("{}.rs", dir_name.to_string_lossy()));
                std::fs::read_to_string(sibling).ok()
            })
            .is_some_and(|parent_text| {
                SHARED_ENV_WORDS
                    .iter()
                    .any(|word| parent_text.contains(word))
            });
        if !SHARED_ENV_WORDS.iter().any(|word| text.contains(word)) && !parent_uses_shared {
            missing.push(format!(
                "{rel_display} does not use GIT_ENV or crate::fixture"
            ));
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "each test binary that runs mxv mounts support/git.rs, whose compile_error! \
         refuses a build without debug assertions, and gives each run GIT_ENV or \
         the ENV of support/fixture.rs, so that no run reads or deletes an item of \
         the login Keychain or waits for the machine's own deadband daemon:\n{}",
        missing.join("\n")
    );
}
