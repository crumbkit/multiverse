//! The commands that read each checkout, beside a submodule whose folder holds
//! another repository than the one whose git directory the checkout keeps.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use crate::support::git;
use crate::{Setup, write_text};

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
