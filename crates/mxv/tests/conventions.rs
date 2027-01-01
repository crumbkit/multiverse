//! Structural CLI and skill checks for `mxv`, plus the test-isolation guard.

use clap::CommandFactory as _;
use mxv::{Cli, TOOL};

#[test]
fn cli_declarations_match_the_command_tree() {
    crumbkit_test::check_cli(&Cli::command(), &TOOL);
}

/// The words by which a test file names the shared variables of each run
/// of mxv: `GIT_ENV` of `support/git.rs`, or `ENV` of `support/fixture.rs`,
/// which a file names by mounting that file.
const SHARED_ENV_WORDS: &[&str] = &["GIT_ENV", "#[path = \"support/fixture.rs\"]"];

/// What each run of mxv in a test must carry, as the support files spell it:
/// the variable that keeps saved secrets off the login Keychain, and a
/// deadband socket that no daemon listens on.
const SHARED_ENV_PAIRS: &[&str] = &[
    "(\"MXV_TEST_KEYCHAIN\", \"1\")",
    "(\"DEADBAND_SOCKET\", \"/nonexistent/deadband.sock\")",
];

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
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&tests).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "conventions.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        if !text.contains("CARGO_BIN_EXE_mxv") {
            continue;
        }
        if !text.contains("#[path = \"support/git.rs\"]") {
            missing.push(format!("{name} does not mount support/git.rs"));
        }
        if !SHARED_ENV_WORDS.iter().any(|word| text.contains(word)) {
            missing.push(format!("{name} does not use GIT_ENV or support/fixture.rs"));
        }
        // A command that set the Keychain variable by hand would lack the
        // other shared variables.
        if text.contains(".env(\"MXV_TEST_KEYCHAIN\"") || text.contains(SHARED_ENV_PAIRS[0]) {
            missing.push(format!(
                "{name} sets MXV_TEST_KEYCHAIN itself in place of GIT_ENV"
            ));
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "each test file that runs mxv mounts support/git.rs, whose compile_error! \
         refuses a build without debug assertions, and gives each run GIT_ENV or \
         the ENV of support/fixture.rs, so that no run reads or deletes an item of \
         the login Keychain or waits for the machine's own deadband daemon:\n{}",
        missing.join("\n")
    );
}
