//! The commands that read each checkout, beside a submodule whose folder holds
//! another repository than the one whose git directory the checkout keeps.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::{Setup, write_text};
use crate::support::git;

/// Returns a setup whose workspace `fix` has the submodule `lib`, which keeps its
/// git directory in its own folder, and the file that its filter makes.
fn with_own_submodule() -> (Setup, PathBuf) {
    let setup = Setup::new();
    let checkout = setup.created("fix");
    let origin = setup.root().join("origin.git").display().to_string();
    git(&checkout, &["clone", "--quiet", &origin, "lib"]);
    let lib = checkout.join("lib");
    write_text(&lib.join("book.txt"), "committed\n");
    git(&lib, &["add", "book.txt"]);
    git(&lib, &["commit", "--quiet", "-m", "Book"]);
    git(&lib, &["push", "--quiet", "origin", "HEAD:refs/heads/lib"]);
    let names = "[submodule \"lib\"]\n\tpath = lib\n\turl = ./lib\n";
    write_text(&checkout.join(".gitmodules"), names);
    git(
        &checkout,
        &["-c", "advice.addEmbeddedRepo=false", "add", "--all"],
    );
    git(&checkout, &["commit", "--quiet", "-m", "Add lib"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD:main"]);
    let (program, ran) = (setup.root().join("filter"), setup.root().join("ran"));
    let script = format!("#!/bin/sh\n: > '{}'\nexec cat\n", ran.display());
    write_text(&program, &script);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let program = program.display().to_string();
    git(&lib, &["config", "filter.named.clean", &program]);
    write_text(&lib.join(".git/info/attributes"), "* filter=named\n");
    // A new time of the file makes git read it.
    write_text(&lib.join("book.txt"), "committed\n");
    (setup, ran)
}

#[test]
fn no_command_reads_the_changes_of_a_submodule_with_its_own_git_directory() {
    let (setup, ran) = with_own_submodule();
    let commands: [&[&str]; 9] = [
        &["status", "-w", "fix"],
        &["show", "fix"],
        &["list"],
        &["sweep", "--dry-run"],
        &["clean", "--all", "--dry-run"],
        &["archive", "fix", "--dry-run"],
        &["archive", "fix", "--force", "--dry-run"],
        &["remove", "fix", "--dry-run"],
        &["new", "other", "--repo", "app"],
    ];
    let mut readers = Vec::new();
    for command in commands {
        let output = setup.command(command).output().unwrap();
        if ran.exists() {
            readers.push(command);
            fs::remove_file(&ran).unwrap();
        }
        // A usage error would read nothing.
        assert_ne!(output.status.code(), Some(2), "{command:?}");
    }
    assert!(
        readers.is_empty(),
        "{readers:?} read the submodule's folder"
    );
    let lib = setup.checkout("fix").join("lib");
    git(&lib, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
    fs::remove_file(&ran).unwrap();
    let all = ["remove", "fix", "--force", "--delete-unmerged", "--yes"];
    assert_eq!(setup.exit(&all), 0);
    assert!(!ran.exists(), "{all:?} read the submodule's folder");
}

#[test]
fn the_status_names_a_submodule_whose_changes_it_does_not_count() {
    let (setup, _) = with_own_submodule();
    let (exit, document) = setup.json(&["status", "-w", "fix"]);
    assert_eq!(exit, 0, "{document}");
    let reason = r#""lib" keeps its git directory in its own folder"#;
    let listed = serde_json::json!([{ "path": "lib", "reason": reason }]);
    let shown = format!("\"uncounted_submodules\":{listed}");
    assert!(document.to_string().contains(&shown), "{document}");
    let output = setup.command(&["status", "-w", "fix"]).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let sentence = format!(
        "with no uncommitted or untracked entries. The changes of the submodule \"lib\" are not counted, because {reason}."
    );
    assert!(text.contains(&sentence), "{text}");
}

/// Returns the folder that each `git -C` command of `text` names.
fn git_folders(text: &str) -> Vec<&str> {
    let commands = text.split("git -C ").skip(1);
    commands
        .filter_map(|rest| rest.split_whitespace().next())
        .collect()
}

/// Returns what each command prints that refuses for the submodule `lib` of the
/// workspace `fix`, with every step that it offers.
fn refusals(setup: &Setup) -> Vec<String> {
    let commands: [&[&str]; 4] = [
        &["remove", "fix", "--dry-run"],
        &["remove", "fix", "--force", "--dry-run"],
        &["archive", "fix", "--dry-run"],
        &["remove", "fix", "--delete-unmerged", "--dry-run"],
    ];
    commands
        .map(|command| {
            let output = setup.command(command).output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{command:?}");
            String::from_utf8(output.stderr).unwrap()
        })
        .into()
}

#[test]
fn no_step_runs_git_in_the_folder_of_a_submodule_with_another_repository() {
    let (setup, _) = with_own_submodule();
    let checkout = setup.checkout("fix");
    let lib = checkout.join("lib");
    git(&lib, &["config", "--unset", "filter.named.clean"]);
    git(&checkout, &["submodule", "--quiet", "absorbgitdirs"]);
    let kept = checkout.join(".git/modules/lib");
    git(&lib, &["branch", "draft"]);
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Mine"];
    let commit = git(&lib, &commit);
    git(&lib, &["update-ref", "refs/heads/draft", commit.trim()]);
    // A commit that no branch holds, for which a refusal can offer a new branch.
    let loose = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Loose"];
    let loose = git(&lib, &loose);
    git(&lib, &["update-ref", "refs/backup/y", loose.trim()]);
    // Another repository takes the folder, with a commit of its own.
    fs::remove_dir_all(&lib).unwrap();
    let origin = setup.root().join("origin.git").display().to_string();
    let clone = ["clone", "--quiet", "--branch", "lib", &origin, "lib"];
    git(&checkout, &clone);
    git(&lib, &["checkout", "--quiet", "-b", "other"]);
    git(&lib, &["commit", "--quiet", "--allow-empty", "-m", "Other"]);
    let [changes, commits, archive, unmerged] = refusals(&setup).try_into().unwrap();
    let inside = lib.display().to_string();
    for text in [&changes, &commits, &archive, &unmerged] {
        let entered = git_folders(text);
        assert!(!entered.contains(&inside.as_str()), "{text}");
        assert!(!text.contains("--ignore-submodules"), "{text}");
        assert!(text.contains("no git command"), "{text}");
        assert!(!text.contains("files are gone"), "{text}");
    }
    let push = format!("git -C {} --work-tree=. push", kept.display());
    assert!(
        commits.contains(&format!("`{push} origin draft`")),
        "{commits}"
    );
    assert!(archive.contains(&push), "{archive}");
    let branch = format!("git -C {} --work-tree=. branch", kept.display());
    assert!(commits.contains(&branch), "{commits}");
    git(
        &kept,
        &["--work-tree=.", "push", "--quiet", "origin", "draft"],
    );
    let sent = git(&setup.root().join("origin.git"), &["rev-parse", "draft"]);
    assert_eq!(sent, commit);
}

#[test]
fn no_step_runs_git_in_a_submodule_with_its_own_git_directory() {
    let (setup, _) = with_own_submodule();
    let lib = setup.checkout("fix").join("lib");
    git(&lib, &["config", "--unset", "filter.named.clean"]);
    git(&lib, &["branch", "draft"]);
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Mine"];
    let commit = git(&lib, &commit);
    git(&lib, &["update-ref", "refs/heads/draft", commit.trim()]);
    // A commit that no branch holds, for which a refusal can offer a new branch.
    git(&lib, &["update-ref", "refs/backup/x", "refs/heads/draft"]);
    let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Other"];
    let commit = git(&lib, &commit);
    git(&lib, &["update-ref", "refs/backup/y", commit.trim()]);
    // A repository inside the submodule, with a commit of its own.
    let origin = setup.root().join("origin.git").display().to_string();
    git(&lib, &["clone", "--quiet", &origin, "inner"]);
    let inner = lib.join("inner");
    git(
        &inner,
        &["commit", "--quiet", "--allow-empty", "-m", "Inner"],
    );
    let texts = refusals(&setup);
    for text in &texts {
        let mut entered = git_folders(text).into_iter();
        assert!(!entered.any(|at| Path::new(at).starts_with(&lib)), "{text}");
        assert!(!text.contains("--ignore-submodules"), "{text}");
    }
    let archive = &texts[2];
    assert!(archive.contains("lib/inner"), "{archive}");
    let step = "Move the submodule that it is part of out of the workspace";
    assert!(archive.contains(step), "{archive}");
}
