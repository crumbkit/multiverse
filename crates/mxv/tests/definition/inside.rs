//! `mxv definition` for a repository inside another one: a submodule of a
//! checkout of a workspace, and any other repository there.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::support::git;
use crate::{Setup, write_text};

/// The manifest of the repository `github.com/acme/lib`.
const LIB: &str = "version = 1\n\n[processes.server]\nargv = [\"bin/lib\"]\n";

/// Makes a workspace of a clone of a repository, and returns the clone.
fn workspace(setup: &Setup) -> PathBuf {
    let root = setup.root();
    let origin = root.join("origin.git").display().to_string();
    let app = setup.repository("app", &[], &origin);
    git(&root, &["clone", "--quiet", "--bare", "app", "origin.git"]);
    git(&app, &["fetch", "--quiet", "origin"]);
    let (exit, document, stderr) = setup.json(&["new", "fix", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    root.join("workspaces/fix/app")
}

/// Makes the repository `github.com/acme/lib` in the folder `folder` of the
/// setup's root.
fn lib(setup: &Setup, folder: &str) -> PathBuf {
    let origin = "https://github.com/acme/lib.git";
    setup.repository(folder, &[("mxv.toml", LIB)], origin)
}

/// Gives the repository at `dir` a filter that makes the file that it returns.
fn with_filter(setup: &Setup, dir: &Path) -> PathBuf {
    let (program, ran) = (setup.root().join("filter"), setup.root().join("ran"));
    let script = format!("#!/bin/sh\n: > '{}'\nexec cat\n", ran.display());
    write_text(&program, &script);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let program = program.display().to_string();
    git(dir, &["config", "filter.named.clean", &program]);
    write_text(&dir.join(".git/info/attributes"), "* filter=named\n");
    // A new time of the file makes git read it.
    write_text(&dir.join("mxv.toml"), LIB);
    ran
}

#[test]
fn a_repository_inside_a_checkout_of_a_workspace_is_refused_and_the_checkout_is_named() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/lib");
    let ran = with_filter(&setup, &lib);
    let given = lib.display().to_string();
    let (exit, document, stderr) = setup.json(&["definition", "--repo", &given]);
    assert!(!ran.exists(), "git read the repository's changes");
    assert_ne!(exit, 0, "{document}{stderr}");
    assert_eq!(document["code"], "mxv::definition::inside_checkout");
    assert_eq!(document["fields"]["dir"], given.as_str(), "{document}");
    let shown = checkout.display().to_string();
    assert_eq!(document["fields"]["checkout"], shown.as_str(), "{document}");
    let (_, _, stderr) = setup.text(&["definition", "--repo", &given]);
    assert!(
        stderr.contains(&format!("inside the checkout \"{shown}\"")),
        "{stderr}"
    );
    assert!(stderr.contains("outside the workspace"), "{stderr}");
    git(&lib, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
}

#[test]
fn a_submodule_whose_git_directory_the_checkout_keeps_has_a_definition() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/lib");
    let names = "[submodule \"lib\"]\n\tpath = lib\n\turl = ./lib\n";
    write_text(&checkout.join(".gitmodules"), names);
    git(
        &checkout,
        &["-c", "advice.addEmbeddedRepo=false", "add", "--all"],
    );
    git(&checkout, &["commit", "--quiet", "-m", "Add lib"]);
    git(&checkout, &["submodule", "--quiet", "absorbgitdirs"]);
    let given = lib.display().to_string();
    for dirty in [false, true] {
        if dirty {
            write_text(&lib.join("new.txt"), "mine\n");
        }
        let (exit, document, stderr) = setup.json(&["definition", "--repo", &given]);
        assert_eq!(exit, 0, "{document}{stderr}");
        assert_eq!(document["data"]["service"], "github.com/acme/lib");
        assert_eq!(document["data"]["dirty"], dirty, "{document}");
    }
}

#[test]
fn a_repository_inside_another_one_has_a_definition_unless_mxv_cannot_read_a_record() {
    let setup = Setup::new();
    workspace(&setup);
    lib(&setup, "alone");
    setup.repository("person", &[], "https://github.com/acme/person.git");
    lib(&setup, "person/lib");
    let exit = |repo: &str| setup.json(&["definition", "--repo", repo]);
    assert_eq!(exit("person/lib").0, 0);
    let records = setup.root().join("state/mxv/workspaces");
    write_text(&records.join("torn.json"), "{");
    let (code, document, stderr) = exit("person/lib");
    assert_ne!(code, 0, "{document}{stderr}");
    assert_eq!(document["code"], "mxv::definition::outer_unknown");
    assert!(document.to_string().contains("torn"), "{document}");
    assert_eq!(exit("alone").0, 0);
}
