//! End-to-end checks that a command line which mxv prints reads back
//! through sh, bash, zsh and fish as the words that mxv meant, with a value
//! that a repository chose.

#![cfg(test)]
#![cfg(unix)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::Command;

use crate::support::{GIT_ENV, PATH, git, repository};

/// Verifies that `line` splits into `expected` words under sh, bash, zsh and fish.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads CRUMBKIT_EVERY_SHELL and invokes installed shells to verify word splitting"
)]
fn check_shell_words(line: &str, expected: &[&str]) {
    let require_all = std::env::var_os("CRUMBKIT_EVERY_SHELL").is_some();
    for (shell, script) in [
        ("sh", "printf '%s\\0' \"$@\""),
        ("bash", "printf '%s\\0' \"$@\""),
        ("zsh", "printf '%s\\0' \"$@\""),
        ("fish", "printf '%s\\0' $argv"),
    ] {
        let eval = if shell == "fish" {
            format!("function __check; {script}; end; __check {line}")
        } else {
            format!("__check() {{ {script}; }}; __check {line}")
        };
        let ran = std::process::Command::new(shell)
            .args(["-c", &eval])
            .output();
        let output = match ran {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !require_all => continue,
            Err(error) => panic!("{shell}: {error}"),
        };
        assert!(
            output.status.success(),
            "{shell} failed on `{line}`: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = output.stdout.strip_suffix(&[0]).unwrap_or(&output.stdout);
        let words: Vec<&str> = if stdout.is_empty() && expected.is_empty() {
            Vec::new()
        } else {
            stdout
                .split(|&b| b == 0)
                .map(|part| std::str::from_utf8(part).unwrap())
                .collect()
        };
        assert_eq!(words, expected, "{shell} split `{line}` unexpectedly");
    }
}

/// Writes `text` to the file at `path`.
fn write(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write in a checkout"
    )]
    fs::write(path, text).unwrap();
}

/// Runs `mxv` with `args` and `--json` in `root`, with every directory of
/// mxv below it, and returns the exit code and the document that it printed.
fn mxv(root: &Path, args: &[&str]) -> (i32, Value) {
    let at = |name: &str| root.join(name).display().to_string();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
        .current_dir(root)
        .env_clear()
        .env("HOME", at("home"))
        .env("PATH", PATH)
        .env("MXV_ROOT", at("mxv"))
        .env("XDG_CONFIG_HOME", at("config"))
        .env("XDG_STATE_HOME", at("state"))
        .env("XDG_DATA_HOME", at("data"))
        .env("XDG_CACHE_HOME", at("cache"));
    for (name, value) in GIT_ENV {
        command = command.env(name, value);
    }
    let output = command.args(args).arg("--json").output().unwrap();
    let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{args:?}: {error}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), document)
}

#[test]
fn the_archive_refusal_for_a_marked_file_names_it_as_one_word_of_git_update_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    repository(&root);
    let (exit, document) = mxv(&root, &["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let checkout = root.join("mxv/triage/app");
    let file = "Jane's notes";
    write(&checkout.join(file), "shared\n");
    git(&checkout, &["add", "--", file]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);
    git(&checkout, &["update-index", "--skip-worktree", "--", file]);
    write(&checkout.join(file), "mine\n");

    let (exit, document) = mxv(&root, &["archive", "-w", "triage", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unkeepable", "{document}");
    let items = document["fields"]["items"].to_string();
    let item = document["fields"]["items"][0].as_str().unwrap_or_default();
    let line = item.split('`').nth(1).unwrap_or_else(|| panic!("{items}"));
    let checkout = checkout.display().to_string();
    check_shell_words(
        line,
        &[
            "git",
            "-C",
            &checkout,
            "update-index",
            "--no-skip-worktree",
            "--",
            file,
        ],
    );
}

#[test]
fn the_archive_refusal_for_a_file_with_a_semicolon_names_it_as_one_word() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    repository(&root);
    let (exit, document) = mxv(&root, &["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let checkout = root.join("mxv/triage/app");
    let file = "a;echo two";
    write(&checkout.join(file), "shared\n");
    git(&checkout, &["add", "--", file]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);
    git(&checkout, &["update-index", "--skip-worktree", "--", file]);
    write(&checkout.join(file), "mine\n");

    let (exit, document) = mxv(&root, &["archive", "-w", "triage", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    let item = document["fields"]["items"][0].as_str().unwrap_or_default();
    let line = item
        .split('`')
        .nth(1)
        .unwrap_or_else(|| panic!("{document}"));
    let checkout = checkout.display().to_string();
    check_shell_words(
        line,
        &[
            "git",
            "-C",
            &checkout,
            "update-index",
            "--no-skip-worktree",
            "--",
            file,
        ],
    );
}
