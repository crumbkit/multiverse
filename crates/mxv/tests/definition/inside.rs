//! `mxv definition`, `mxv new` and `mxv add` for a repository inside another one: a
//! submodule or a linked worktree of a checkout of a workspace, and any other
//! repository there.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::support::{PATH, git};
use crate::{Setup, write_text};

/// The manifest of the repository `github.com/acme/lib`.
const LIB: &str = "version = 1\n\n[processes.server]\nargv = [\"bin/lib\"]\n";

/// The origin of that repository, by which `mxv definition` names its service.
const LIB_URL: &str = "https://github.com/acme/lib.git";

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
    setup.repository(folder, &[("mxv.toml", LIB)], LIB_URL)
}

/// Returns the repository `lib.git` on this disk, from which `mxv new` and `mxv add`
/// can clone.
fn origin(setup: &Setup) -> String {
    setup.root().join("lib.git").display().to_string()
}

/// Copies the repository at `dir` to its [`origin`], and fetches the branch there.
fn with_origin(setup: &Setup, dir: &Path) {
    let origin = origin(setup);
    git(dir, &["clone", "--quiet", "--bare", ".", &origin]);
    let branch = "main:refs/remotes/origin/main";
    git(dir, &["fetch", "--quiet", &origin, branch]);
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
    assert_eq!(document["code"], "mxv::repository::inside_checkout");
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
    assert_eq!(document["code"], "mxv::repository::outer_unknown");
    assert!(document.to_string().contains("torn"), "{document}");
    assert_eq!(exit("alone").0, 0);
}

/// Sets the top directory that the repository at `dir` names to `tree`.
fn set_tree(dir: &Path, tree: &str) {
    git(dir, &["config", "core.worktree", tree]);
}

/// Checks that each of the three commands refuses the repository in `named` and does
/// not start the filter of the repository at `dir`, which is the one that git finds
/// there. `variables` are added to those of the setup.
fn refused(setup: &Setup, named: &Path, dir: &Path, variables: &[(&str, &Path)]) {
    let named = named.display().to_string();
    let (origin, ran) = (origin(setup), setup.root().join("ran"));
    let commands: [&[&str]; 3] = [
        &["definition", "--repo", &named],
        &["new", "other", "--repo", &named],
        &[
            "add",
            "--workspace",
            "fix",
            "--repo",
            &named,
            "--as",
            "other",
        ],
    ];
    let mut wrong = Vec::new();
    for command in commands {
        // Another state directory has no workspace to add to.
        if command[0] == "add" && !variables.is_empty() {
            continue;
        }
        let url = if command[0] == "definition" {
            LIB_URL
        } else {
            &origin
        };
        git(dir, &["remote", "set-url", "origin", url]);
        let mut run = setup.command(command).arg("--json");
        for (name, value) in variables {
            run = run.env(name, value);
        }
        let output = run.output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        // Each command is judged by itself, so the file goes before the next one.
        let read = ran.exists();
        if read {
            fs::remove_file(&ran).unwrap();
        }
        let code = r#""code":"mxv::repository::inside_checkout""#;
        if read || !text.contains(code) {
            wrong.push(format!(
                "{} read the repository: {read}; {text}",
                command[0]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn each_command_refuses_a_repository_in_an_ignored_folder_of_a_checkout() {
    let setup = Setup::new();
    workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_origin(&setup, &lib);
    let ran = with_filter(&setup, &lib);
    refused(&setup, &lib, &lib, &[]);
    // The folder below its top directory is the same repository.
    write_text(&lib.join("src/notes.txt"), "mine\n");
    refused(&setup, &lib.join("src"), &lib, &[]);
    // A marker inside the checkout makes no workspace of the folder around it.
    write_text(&lib.parent().unwrap().join(".deadband-workspace"), "");
    refused(&setup, &lib, &lib, &[]);
    git(&lib, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
}

#[test]
fn each_command_refuses_a_repository_that_spells_its_top_directory_in_other_letters() {
    let setup = Setup::new();
    workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_origin(&setup, &lib);
    let ran = with_filter(&setup, &lib);
    let other = setup.root().join("WORKSPACES/fix/app/target/lib");
    // On a disk that tells the letter cases apart, the spelling names no folder.
    if !other.exists() {
        return;
    }
    set_tree(&lib, &other.display().to_string());
    refused(&setup, &lib, &lib, &[]);
    refused(&setup, &other, &lib, &[]);
    git(&lib, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
}

#[test]
fn each_command_refuses_a_repository_that_names_a_top_directory_outside_the_checkout() {
    let setup = Setup::new();
    workspace(&setup);
    let inner = lib(&setup, "workspaces/fix/app/target/lib");
    let outside = lib(&setup, "outside");
    with_origin(&setup, &outside);
    let ran = with_filter(&setup, &outside);
    set_tree(&inner, &outside.display().to_string());
    refused(&setup, &inner, &outside, &[]);
    git(&outside, &["--no-optional-locks", "status"]);
    assert!(ran.exists(), "the filter does not run");
}

#[test]
fn each_command_refuses_a_repository_outside_that_names_a_top_directory_in_the_checkout() {
    let setup = Setup::new();
    workspace(&setup);
    let inner = lib(&setup, "workspaces/fix/app/target/lib");
    let outside = lib(&setup, "outside");
    with_origin(&setup, &inner);
    with_filter(&setup, &inner);
    set_tree(&outside, &inner.display().to_string());
    refused(&setup, &outside, &inner, &[]);
}

#[test]
fn another_home_or_state_directory_finds_the_workspace_by_its_marker() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_origin(&setup, &lib);
    with_filter(&setup, &lib);
    assert!(checkout.with_file_name(".deadband-workspace").is_file());
    let other = setup.root().join("other");
    fs::create_dir(&other).unwrap();
    refused(&setup, &lib, &lib, &[("XDG_STATE_HOME", &other)]);
    refused(
        &setup,
        &lib,
        &lib,
        &[("HOME", &other), ("XDG_STATE_HOME", &other)],
    );
    // Without the marker, the record says where the workspace is.
    fs::remove_file(checkout.with_file_name(".deadband-workspace")).unwrap();
    refused(&setup, &lib, &lib, &[]);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test renames the folder as a person does"
)]
fn a_workspace_whose_folder_got_another_name_is_found_by_its_marker() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_origin(&setup, &lib);
    with_filter(&setup, &lib);
    let renamed = setup.root().join("workspaces/renamed");
    fs::rename(checkout.parent().unwrap(), &renamed).unwrap();
    let lib = renamed.join("app/target/lib");
    let other = setup.root().join("other");
    refused(&setup, &lib, &lib, &[("XDG_STATE_HOME", &other)]);
    let named = lib.display().to_string();
    let (_, document, _) = setup.json(&["definition", "--repo", &named]);
    let shown = renamed.join("app").display().to_string();
    assert_eq!(document["fields"]["checkout"], shown.as_str(), "{document}");
}

#[test]
fn a_worktree_inside_a_checkout_is_read_when_the_repository_of_the_checkout_keeps_it() {
    for kind in [&[][..], &["--no-clone"]] {
        let setup = Setup::new();
        let app = lib(&setup, "app");
        let root = setup.root();
        git(&root, &["clone", "--quiet", "--bare", "app", "origin.git"]);
        let origin = root.join("origin.git").display().to_string();
        git(&app, &["remote", "set-url", "origin", &origin]);
        git(&app, &["fetch", "--quiet", "origin"]);
        let (exit, document, stderr) =
            setup.json(&[&["new", "fix", "--repo", "app"], kind].concat());
        assert_eq!(exit, 0, "{document}{stderr}");
        let checkout = root.join("workspaces/fix/app");
        git(&checkout, &["remote", "set-url", "origin", LIB_URL]);
        let kept = checkout.join(".claude/worktrees/x");
        let folder = kept.display().to_string();
        let add = ["worktree", "add", "--quiet", "--detach"];
        git(&checkout, &[&add[..], &[&folder]].concat());
        for dirty in [false, true] {
            if dirty {
                write_text(&kept.join("new.txt"), "mine\n");
            }
            let (exit, document, stderr) = setup.json(&["definition", "--repo", &folder]);
            assert_eq!(exit, 0, "{kind:?}: {document}{stderr}");
            assert_eq!(document["data"]["dirty"], dirty, "{document}");
        }

        // A worktree of another clone, whose own repository names a filter.
        let person = lib(&setup, "person");
        let other = checkout.join(".claude/worktrees/y");
        git(&person, &[&add[..], &[other.to_str().unwrap()]].concat());
        with_origin(&setup, &person);
        let ran = with_filter(&setup, &person);
        write_text(&other.join("mxv.toml"), LIB);
        refused(&setup, &other, &person, &[]);
        git(&other, &["--no-optional-locks", "status"]);
        assert!(ran.exists(), "the filter does not run");
    }
}

/// Runs `command` of mxv again and again, each time with a git that runs the shell
/// line `change` before another one of its commands, until it makes no change any
/// more. Checks after each run that no filter ran, and undoes the change with
/// `restore`. Returns what each run printed, the one without a change last.
fn changed_before_each(
    setup: &Setup,
    command: &[&str],
    change: &str,
    restore: &dyn Fn(),
) -> Vec<String> {
    let root = setup.root();
    let (programs, count) = (root.join("programs"), root.join("count"));
    let script = format!(
        "#!/bin/sh\nPATH='{PATH}'\necho x >> '{count}'\nif [ $(grep -c x '{count}') -ge \"$AT\" ] && mkdir '{count}.done' 2>/dev/null; then {change}; fi\nexec git \"$@\"\n",
        count = count.display()
    );
    write_text(&programs.join("git"), &script);
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(programs.join("git"), mode).unwrap();
    let done = root.join("count.done");
    let mut printed = Vec::new();
    loop {
        write_text(&count, "");
        let at = printed.len() + 1;
        let run = setup
            .command(command)
            .arg("--json")
            .env("AT", at.to_string());
        let run = run.env("PATH", format!("{}:{PATH}", programs.display()));
        let output = run.output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            !root.join("ran").exists(),
            "{command:?} read the other repository after a change before its git command {at}: {text}"
        );
        if !done.exists() {
            printed.push(text);
            return printed;
        }
        fs::remove_dir(&done).unwrap();
        restore();
        printed.push(text);
    }
}

/// Makes a workspace with the linked worktree `.claude/worktrees/x`, and a repository
/// elsewhere with a filter. Returns the worktree's folder, the text of its `.git`
/// file, and the text that leads to the other repository.
fn worktree_and_other(setup: &Setup) -> (PathBuf, String, String) {
    let checkout = workspace(setup);
    git(&checkout, &["remote", "set-url", "origin", LIB_URL]);
    let kept = checkout.join(".claude/worktrees/x");
    let add = ["worktree", "add", "--quiet", "--detach"];
    git(&checkout, &[&add[..], &[kept.to_str().unwrap()]].concat());
    let manifest = format!("clone_on_new = [\"cache/\"]\n{LIB}");
    let other = setup.repository("other", &[("mxv.toml", &manifest)], LIB_URL);
    with_filter(setup, &other);
    let common = ["rev-parse", "--path-format=absolute", "--git-dir"];
    let own = format!("gitdir: {}", git(&kept, &common));
    let leads = format!("gitdir: {}\n", other.join(".git").display());
    write_text(&kept.join("mxv.toml"), &manifest);
    write_text(&kept.join(".gitignore"), "cache/\n");
    write_text(&kept.join("cache/kept.txt"), "kept\n");
    (kept, own, leads)
}

/// Gives `from` the name `to`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test moves a folder as another program does"
)]
fn rename(from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
}

/// Checks that the filter of [`with_filter`] runs once git reads `folder`.
fn filter_runs(setup: &Setup, folder: &Path) {
    git(folder, &["--no-optional-locks", "status"]);
    assert!(setup.root().join("ran").exists(), "the filter does not run");
}

#[test]
fn a_definition_does_not_read_a_repository_that_appears_after_the_check() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let url = "https://github.com/acme/app.git";
    git(&checkout, &["remote", "set-url", "origin", url]);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_filter(&setup, &lib);
    let (own, aside) = (lib.join(".git"), setup.root().join("aside"));
    let back = || rename(&own, &aside);
    rename(&own, &aside);
    let named = lib.display().to_string();
    let change = format!("mv '{}' '{}'", aside.display(), own.display());
    let command = ["definition", "--repo", &named];
    let printed = changed_before_each(&setup, &command, &change, &back);
    let has = |code: &str| printed.iter().any(|text| text.contains(code));
    assert!(has("mxv::repository::inside_checkout"), "{printed:?}");
    assert!(!has("\"service\":\"github.com/acme/lib\""), "{printed:?}");
    rename(&aside, &own);
    filter_runs(&setup, &lib);
}

#[test]
fn a_definition_reads_a_worktree_through_the_git_directory_that_the_check_found() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let command = ["definition", "--repo", &named];
    let back = || write_text(&file, &own);
    changed_before_each(&setup, &command, &change, &back);
    // Without its file, git finds the checkout around the folder.
    let change = format!("rm '{}'", file.display());
    let printed = changed_before_each(&setup, &command, &change, &back);
    let replaced = "mxv::repository::replaced";
    let has = printed.iter().any(|text| text.contains(replaced));
    assert!(has, "{printed:?}");
    write_text(&file, &leads);
    filter_runs(&setup, &kept);
}

#[test]
fn a_new_checkout_takes_ignored_folders_through_the_git_directory_that_the_checkout_keeps() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let url = setup.root().join("origin.git").display().to_string();
    git(&kept, &["remote", "set-url", "origin", &url]);
    let person = setup.root().join("app");
    let listing = "version = 1\n\n[workspace]\nrepos = [\"github.com/acme/person\"]\n";
    write_text(&person.join("mxv.toml"), listing);
    git(&person, &["add", "mxv.toml"]);
    git(&person, &["commit", "--quiet", "-m", "List"]);
    git(&person, &["push", "--quiet", "origin", "HEAD:main"]);
    let second = setup.root().join("other");
    with_origin(&setup, &second);
    git(&second, &["remote", "set-url", "origin", &origin(&setup)]);
    let (exit, document, stderr) = setup.json(&["new", "second", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let commands: [&[&str]; 3] = [
        &["new", "next", "--from", &named, "--dry-run"],
        &["new", "next", "--repo", &named, "--dry-run"],
        &[
            "add",
            "--workspace",
            "second",
            "--repo",
            &named,
            "--as",
            "next",
            "--dry-run",
        ],
    ];
    for command in commands {
        let printed = changed_before_each(&setup, command, &change, &|| write_text(&file, &own));
        let last = printed.last().unwrap();
        assert!(last.contains(": cache/"), "{last}");
    }
    write_text(&file, &leads);
    filter_runs(&setup, &kept);
}
