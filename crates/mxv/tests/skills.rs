//! End-to-end tests of the `mxv skills` commands. Each test runs the built
//! binary with `HOME` set to a temporary directory of its own, so no test
//! installs into the real home directory.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]
// clippy allows `unwrap` only in code under `cfg(test)`, and an integration
// test's helper functions are not under it without this attribute.
#![cfg(test)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests take only the variables of each run from the helper, and make no repository"
)]
mod support;

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, OutputAssert};
use tempfile::TempDir;

/// Returns a temporary home with an empty `.agents/skills` directory.
fn home() -> TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".agents").join("skills")).unwrap();
    home
}

/// Runs the built `mxv` binary with `args`, a cleared environment, `HOME`
/// set to `home` and the XDG directories under it, and returns its output
/// for assertions.
fn mxv(home: &Path, args: &[&str]) -> OutputAssert {
    Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(args)
        .current_dir(home)
        .env_clear()
        .envs(support::GIT_ENV.iter().copied())
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .assert()
}

/// Returns the standard output of a run as a JSON value.
fn json(output: &OutputAssert) -> Value {
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

#[test]
fn skills_install_writes_the_skill_with_metadata_naming_mxv() {
    let home = home();

    let output = mxv(home.path(), &["skills", "install", "--json"]).success();

    assert_eq!(json(&output)["data"][0]["state"], "written");
    let text = fs::read_to_string(home.path().join(".agents/skills/mxv/SKILL.md")).unwrap();
    assert!(text.starts_with("---\nname: mxv\n"), "{text}");
    assert!(
        text.contains("metadata:\n  tool: \"mxv\"\n  version: \""),
        "{text}"
    );
}

#[test]
fn skills_check_exits_with_1_and_names_a_missing_copy() {
    let home = home();

    let output = mxv(home.path(), &["skills", "check"]).code(1);

    let stdout = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    assert!(stdout.contains("missing"), "{stdout}");
    assert!(stdout.contains(".agents/skills"), "{stdout}");
}

#[test]
fn skills_check_exits_with_0_and_prints_no_row_after_install() {
    let home = home();
    mxv(home.path(), &["skills", "install"]).success();

    let output = mxv(home.path(), &["skills", "check"]).success();

    assert_eq!(output.get_output().stdout, [] as [u8; 0]);
}

#[test]
fn skills_check_exits_with_1_when_the_copy_was_edited() {
    let home = home();
    mxv(home.path(), &["skills", "install"]).success();
    let file = home.path().join(".agents/skills/mxv/SKILL.md");
    let edited = fs::read_to_string(&file).unwrap() + "An edit.\n";
    #[expect(
        clippy::disallowed_methods,
        reason = "the test edits the installed copy, as a person might"
    )]
    fs::write(&file, edited).unwrap();

    let output = mxv(home.path(), &["skills", "check", "--json"]).code(1);

    assert_eq!(json(&output)["data"][0]["state"], "differs");
}

#[test]
fn skills_print_prints_the_embedded_skill() {
    let home = home();

    mxv(home.path(), &["skills", "print"])
        .success()
        .stdout_eq(include_str!("../skills/mxv/SKILL.md"));
}

#[test]
fn skills_install_writes_the_mxv_and_spring_clean_skills() {
    let home = home();

    let output = mxv(home.path(), &["skills", "install", "--json"]).success();

    let rows = json(&output)["data"].as_array().unwrap().clone();
    assert!(rows.iter().all(|row| row["state"] == "written"), "{rows:?}");
    for name in ["mxv", "spring-clean"] {
        let text = fs::read_to_string(
            home.path()
                .join(".agents/skills")
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap();
        assert!(text.starts_with(&format!("---\nname: {name}\n")), "{text}");
    }
    mxv(home.path(), &["skills", "check"]).success();
}

/// Returns each command in backquotes in `text` that starts with `mxv `,
/// such as `mxv clean --all --dry-run`.
fn commands(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|quoted| quoted.starts_with("mxv "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_spring_clean_skill_names_only_commands_mxv_accepts() {
    let home = home();
    let text = include_str!("../skills/spring-clean/SKILL.md");
    let named = commands(text);
    assert!(
        named.iter().any(|command| command.starts_with("mxv clean")),
        "{named:?}"
    );

    for command in &named {
        let words: Vec<&str> = command.split_whitespace().skip(1).collect();
        let path: Vec<&str> = words
            .iter()
            .copied()
            .take_while(|word| !word.starts_with('-') && *word != "NAME")
            .collect();
        let mut args = path.clone();
        args.push("--help");
        let output = mxv(home.path(), &args).success();
        let help = String::from_utf8(output.get_output().stdout.clone()).unwrap();
        for flag in words.iter().filter(|word| word.starts_with("--")) {
            let flag = flag.split('=').next().unwrap();
            assert!(help.contains(flag), "`{command}`: {flag} is not in {help}");
        }
    }
}

#[test]
fn the_spring_clean_skill_passes_expire_only_in_the_step_that_needs_the_persons_request() {
    let text = include_str!("../skills/spring-clean/SKILL.md");
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (before, third) = joined.split_once(" 3. ").unwrap();
    let (third, after) = third.split_once("## Report").unwrap();
    assert!(!before.contains("--expire"), "{before}");
    assert!(!after.contains("--expire"), "{after}");
    assert!(
        before.ends_with("`mxv clean --all` deletes no archive. Step 3 deals with archives older than retain, and asks the person first."),
        "{before}"
    );
    for line in [
        "Run `mxv clean --expire --dry-run` and show the person each archive it would delete, with its age, its size, its docker volumes, its ignored files and its service data, and each archive it keeps, with the reason.",
        "Say that the secrets saved for the workspace of each archive go too.",
        "Run `mxv clean --expire NAME... --yes` only when the person asked in this session to delete the archives the dry run showed.",
        "Otherwise, tell the person to run `mxv clean --expire` in their own terminal, where mxv asks them before it deletes the archives.",
        "Once the person has agreed, run `mxv clean --expire NAME... --yes` with exactly the names of the archives that the person agreed to. Do not ask again.",
        "Write each name out in the command, and do not run it when the person agreed to no archive, because without a name it deletes every archive that has expired.",
        "An archive that the person did not see is not named, so it stays until the next clean-up.",
        "When a row says `kept`, that archive stays: report its reason, and delete it in no other way.",
    ] {
        assert!(third.contains(line), "{line}: {third}");
    }
    // Each `--yes` stands behind names, so it deletes nothing that the person
    // did not see.
    assert!(!joined.contains("--expire --yes"), "{joined}");
    assert_eq!(
        joined.matches("--expire NAME... --yes").count(),
        2,
        "{joined}"
    );
    let (_, agreed) = third.split_once("Once the person has agreed").unwrap();
    let (agreed, _) = agreed.split_once("Delete another archive").unwrap();
    for other in ["--dry-run", "mxv remove"] {
        assert!(!agreed.contains(other), "{other}: {agreed}");
    }
    assert!(
        after.contains(
            "name the archives older than retain that wait for the person's yes, and their size"
        ),
        "{after}"
    );
}

#[test]
fn the_skill_checks_the_grants_of_the_agents_workspace_and_passes_optional_secrets() {
    let home = home();

    let output = mxv(home.path(), &["skills", "print"]).success();

    let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    assert!(text.contains("`mxv grant --list NAME`"), "{text}");
    assert!(!text.contains("`mxv grant --list`"), "{text}");
    assert!(text.contains("it starts without it"), "{text}");
}

#[test]
fn the_mxv_skill_finishes_a_workspace_in_one_line_without_a_dry_run_first() {
    let home = home();

    let output = mxv(home.path(), &["skills", "print"]).success();

    let text = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    let (_, finish) = text.split_once("## Finish with a workspace").unwrap();
    let (finish, _) = finish.split_once("\n## ").unwrap();
    assert!(
        finish
            .trim_start()
            .starts_with("Run `mxv down -w NAME && mxv archive NAME`, with no dry run first."),
        "{finish}"
    );
    for words in [
        "browser-test output",
        "`mxv restore NAME`",
        "If it stops, repeat `mxv archive NAME`",
        "Use `mxv remove NAME` only to delete work",
    ] {
        assert!(finish.contains(words), "{words}: {finish}");
    }
}
