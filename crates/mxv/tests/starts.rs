//! End-to-end tests of `--branch` and `--pr`, with which `mxv new` and
//! `mxv add` start a clone on a branch that the origin already has.
//!
//! Each test builds the repositories `api` and `web`, each with a bare
//! origin of its own, in a temporary directory, and runs the built `mxv`
//! without a terminal, as an agent runs it.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write and read the files that a person and mxv write"
)]

#[path = "support/grants.rs"]
#[expect(
    dead_code,
    reason = "the tests grant every workspace through grant_all, never through before"
)]
mod grants;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests build two repositories of their own, and the helper builds one"
)]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};

struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for name in ["api", "web"] {
            let (seed, bare) = (format!("{name}-work"), format!("{name}.git"));
            git(
                &setup.root(),
                &["init", "--quiet", "--initial-branch=main", &seed],
            );
            let work = setup.work(name);
            git(
                &work,
                &["commit", "--quiet", "--allow-empty", "-m", "Start"],
            );
            git(&setup.root(), &["clone", "--quiet", "--bare", &seed, &bare]);
            git(&setup.root(), &["clone", "--quiet", &bare, name]);
            let origin = setup.origin(name).display().to_string();
            git(&work, &["remote", "add", "origin", &origin]);
        }
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn origin(&self, name: &str) -> PathBuf {
        self.root().join(format!("{name}.git"))
    }

    /// The repository in which another person works on the origin of `name`.
    fn work(&self, name: &str) -> PathBuf {
        self.root().join(format!("{name}-work"))
    }

    /// Pushes a commit with `text` as the `mxv.toml` to `branch` of the
    /// origin of `name`, and returns the commit.
    fn push(&self, name: &str, branch: &str, text: &str) -> String {
        let work = self.work(name);
        fs::write(work.join("mxv.toml"), text).unwrap();
        git(&work, &["add", "mxv.toml"]);
        let message = format!("Work on {branch}");
        git(
            &work,
            &["commit", "--quiet", "--allow-empty", "-m", &message],
        );
        let target = format!("HEAD:refs/heads/{branch}");
        git(&work, &["push", "--quiet", "origin", &target]);
        git(&work, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn pull_request(&self, name: &str, number: u32, commit: &str) {
        let reference = format!("refs/pull/{number}/head");
        git(&self.origin(name), &["update-ref", &reference, commit]);
    }

    fn command(&self, args: &[&str]) -> Command {
        let at = |name: &str| self.root().join(name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(self.root())
            .env_clear()
            .env("PATH", PATH)
            .env("HOME", at("home"))
            .env("MXV_ROOT", at("mxv"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_STATE_HOME", at("state"));
        for (name, value) in GIT_ENV {
            command = command.env(name, value);
        }
        command
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?} printed no JSON ({error}): {output:?}"));
        (output.status.code().unwrap(), document)
    }

    /// Returns the whole result of `args`.
    fn done(&self, args: &[&str]) -> Value {
        let (exit, document) = self.json(&[args, &["--full"]].concat());
        assert_eq!(exit, 0, "{args:?}: {document}");
        document["data"].clone()
    }

    /// Returns the refusal of `args`, after a check that a dry run of them
    /// gives the same code, message and fields, and that neither leaves a
    /// workspace. `args` start with `new triage`.
    fn refused(&self, args: &[&str]) -> Value {
        let mut documents = Vec::new();
        for extra in [&["--dry-run"][..], &[]] {
            let (exit, mut document) = self.json(&[args, extra].concat());
            assert_eq!(exit, 1, "{args:?} {extra:?}: {document}");
            assert!(!self.root().join("mxv/triage").exists(), "{args:?}");
            assert_eq!(self.done(&["list"]), json!([]), "{args:?}");
            if extra == ["--dry-run"] {
                let object = document.as_object_mut().unwrap();
                object.remove("recovery");
                object.remove("alternatives");
            }
            documents.push(document);
        }
        let run = documents.pop().unwrap();
        for (key, value) in documents.pop().unwrap().as_object().unwrap() {
            assert_eq!(&run[key], value, "{key} of {args:?}");
        }
        run
    }

    fn usage(&self, args: &[&str]) -> String {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn checkout(&self, workspace: &str, folder: &str) -> PathBuf {
        self.root().join("mxv").join(workspace).join(folder)
    }
}

fn commit(checkout: &Path, file: &str) -> String {
    fs::write(checkout.join(file), "text\n").unwrap();
    git(checkout, &["add", file]);
    git(checkout, &["commit", "--quiet", "-m", file]);
    git(checkout, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn run(line: &str) -> Value {
    json!({"kind": "run", "call": line})
}

#[test]
fn a_workspace_on_a_branch_of_the_origin_prints_that_branch_and_its_plain_push_updates_it() {
    let setup = Setup::new();
    let tip = setup.push("api", "login", "");
    let new = setup.done(&["new", "triage", "--repo", "api", "--branch", "login"]);
    assert_eq!(new["branch"], "login");
    assert_eq!(new["checkouts"][0]["branch"], "login");
    assert_eq!(new["checkouts"][0]["base"], "refs/remotes/origin/main");
    assert_eq!(new["checkouts"][0]["commit"], tip.as_str());
    let list = setup.done(&["list"]);
    assert_eq!(list[0]["branch"], "login");
    let checkout = setup.checkout("triage", "api");
    let own = commit(&checkout, "fix.md");
    git(&checkout, &["push", "--quiet"]);
    let pushed = git(&setup.origin("api"), &["rev-parse", "refs/heads/login"]);
    assert_eq!(pushed.trim(), own);
}

#[test]
fn a_pull_request_starts_on_its_branch_and_a_dry_run_plans_the_same_one() {
    let setup = Setup::new();
    let tip = setup.push("api", "fix/login", "");
    setup.pull_request("api", 7, &tip);
    let args = ["new", "triage", "--repo", "api", "--pr", "7"];
    let planned = setup.done(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(planned["branch"], "fix/login");
    assert_eq!(planned["checkouts"][0]["commit"], Value::Null);
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert_eq!(setup.done(&["list"]), json!([]));
    let new = setup.done(&args);
    assert_eq!(new["branch"], "fix/login");
    assert_eq!(new["checkouts"][0]["commit"], tip.as_str());
}

#[test]
fn each_flag_applies_to_the_repository_right_before_it() {
    let setup = Setup::new();
    let api = setup.push("api", "login", "");
    let web = setup.push("web", "login", "");
    setup.pull_request("api", 7, &api);
    setup.pull_request("web", 7, &web);
    for (name, words, branches) in [
        (
            "one",
            &["--repo", "api", "--branch", "login", "--repo", "web"][..],
            ["login", "one"],
        ),
        (
            "two",
            &["--repo", "api", "--repo", "web", "--branch", "login"],
            ["two", "login"],
        ),
        (
            "three",
            &["--repo", "api,web", "--branch", "login"],
            ["three", "login"],
        ),
        (
            "four",
            &[
                "--repo", "api", "--pr", "7", "--as", "server", "--repo", "web", "--branch",
                "login",
            ],
            ["login", "login"],
        ),
    ] {
        let new = setup.done(&[&["new", name, "--dry-run"][..], words].concat());
        let checkouts = new["checkouts"].as_array().unwrap();
        for (checkout, branch) in checkouts.iter().zip(branches) {
            assert_eq!(checkout["branch"], branch, "{words:?}: {new}");
        }
    }
}

#[test]
fn a_flag_before_every_repository_and_two_for_one_are_usage_errors() {
    let setup = Setup::new();
    for (words, message) in [
        (
            &["--branch", "x", "--repo", "api"][..],
            "--branch \"x\" comes before any --repo, and applies to the --repo right before it",
        ),
        (
            &["--pr", "7", "--repo", "api"],
            "--pr 7 comes before any --repo, and applies to the --repo right before it",
        ),
        (
            &["--repo", "api", "--branch", "x", "--pr", "7"],
            "--branch \"x\" and --pr 7 both follow --repo \"api\", which takes at most one of them",
        ),
        (
            &["--repo", "api", "--pr", "7", "--pr", "8", "--repo", "web"],
            "--pr 7 and --pr 8 both follow --repo \"api\", which takes at most one of them",
        ),
        (&["--repo", "api", "--pr", "0"], "--pr"),
        (&["--repo", "api", "--pr", "seven"], "--pr"),
    ] {
        let printed = setup.usage(&[&["new", "triage"][..], words].concat());
        assert!(printed.contains(message), "{words:?}: {printed}");
    }
    for words in [
        &["--repo", "api", "--branch", "x", "--pr", "7"][..],
        &["--needed", "--branch", "x"],
        &["--needed", "--pr", "7"],
    ] {
        let printed = setup.usage(&[&["add", "-w", "triage"][..], words].concat());
        assert!(
            printed.contains("cannot be used with"),
            "{words:?}: {printed}"
        );
    }
}

#[test]
fn a_branch_that_the_origin_lacks_names_the_listing_of_its_branches() {
    let setup = Setup::new();
    let origin = setup.origin("api").display().to_string();
    let refused = setup.refused(&["new", "triage", "--repo", "api", "--branch", "gone"]);
    assert_eq!(refused["code"], "mxv::branch::not_found");
    assert_eq!(
        refused["message"],
        format!("the origin \"{origin}\" has no branch \"gone\"")
    );
    assert_eq!(refused["fields"]["branch"], "gone");
    assert_eq!(refused["fields"]["origin"], origin.as_str());
    assert_eq!(
        refused["recovery"],
        json!({
            "kind": "program",
            "program": "git",
            "args": ["ls-remote", origin, "refs/heads/*"],
            "run": format!("git ls-remote {origin} 'refs/heads/*'"),
        })
    );
    assert_eq!(
        refused["alternatives"],
        json!([{"kind": "hint", "text": "leave out `--branch` to start a new branch"}])
    );
}

#[test]
fn the_default_branch_names_the_command_without_the_flag_and_keeps_every_other_word() {
    let setup = Setup::new();
    setup.push("web", "login", "");
    let refused = setup.refused(&["new", "triage", "--repo", "api", "--branch", "main"]);
    assert_eq!(refused["code"], "mxv::branch::is_default");
    assert_eq!(
        refused["recovery"],
        run("mxv new triage --repo api --no-sweep")
    );
    let refused = setup.refused(&[
        "new",
        "triage",
        "--repo",
        "web",
        "--as",
        "site",
        "--branch",
        "login",
        "--repo",
        "api",
        "--branch",
        "main",
        "--no-clone",
        "--no-sweep",
    ]);
    assert_eq!(
        refused["recovery"],
        run("mxv new triage --repo web --as site --branch login --repo api --no-clone --no-sweep")
    );
}

#[test]
fn a_name_that_mxv_does_not_take_is_refused_before_any_contact_and_escaped() {
    let setup = Setup::new();
    fs::remove_dir_all(setup.origin("api")).unwrap();
    let refused = setup.refused(&["new", "triage", "--repo", "api", "--branch", "a`id`\nb"]);
    assert_eq!(refused["code"], "mxv::branch::invalid");
    assert_eq!(
        refused["message"],
        "mxv does not take the branch name \"a\\u{60}id\\u{60}\\u{a}b\": it holds a character other than ASCII letters, digits and / . _ - + @ # ="
    );
    assert_eq!(
        refused["recovery"],
        json!({
            "kind": "after",
            "repair": "push the commits under another name with `git push origin <OLD>:refs/heads/<NEW>`",
            "then": {"kind": "run", "call": "mxv new triage --repo api --branch <BRANCH> --no-sweep"},
        })
    );
    let refused = setup.refused(&["new", "triage", "--repo", "api", "--branch=--upload-pack=x"]);
    assert_eq!(refused["code"], "mxv::branch::invalid");
}

#[test]
fn a_pull_request_of_a_fork_an_unknown_one_and_an_ambiguous_one_are_refused() {
    let setup = Setup::new();
    let args = ["new", "triage", "--repo", "api", "--pr", "7", "--no-sweep"];
    let refused = setup.refused(&args);
    assert_eq!(refused["code"], "mxv::pull_request::not_found");
    assert_eq!(refused["fields"]["pull_request"], 7);
    assert_eq!(
        refused["recovery"],
        run("mxv new triage --repo api --branch <BRANCH> --no-sweep")
    );

    let fork = setup.push("api", "fork", "");
    git(
        &setup.origin("api"),
        &["update-ref", "-d", "refs/heads/fork"],
    );
    setup.pull_request("api", 7, &fork);
    let refused = setup.refused(&args);
    assert_eq!(refused["code"], "mxv::pull_request::no_branch");
    assert_eq!(refused["recovery"], json!({"kind": "retry"}));
    let message = refused["message"].as_str().unwrap();
    assert!(
        message.contains("mxv does not check out a fork"),
        "{message}"
    );

    for branch in ["login", "login-2", "a`b"] {
        let reference = format!("refs/heads/{branch}");
        git(&setup.origin("api"), &["update-ref", &reference, &fork]);
    }
    let refused = setup.refused(&args);
    assert_eq!(refused["code"], "mxv::pull_request::several_branches");
    assert_eq!(
        refused["fields"]["branches"],
        json!(["a`b", "login", "login-2"])
    );
    assert_eq!(
        refused["recovery"],
        run("mxv new triage --repo api --branch login --no-sweep")
    );
    assert_eq!(
        refused["alternatives"],
        json!([run("mxv new triage --repo api --branch login-2 --no-sweep")])
    );
}

#[test]
fn add_starts_on_a_branch_and_its_refusals_name_the_workspace() {
    let setup = Setup::new();
    let tip = setup.push("web", "login", "");
    setup.pull_request("web", 7, &tip);
    setup.done(&["new", "triage", "--repo", "api"]);
    let (exit, refused) = setup.json(&[
        "add",
        "-w",
        "triage",
        "--repo",
        "web",
        "--branch",
        "main",
        "--no-clone",
    ]);
    assert_eq!(exit, 1, "{refused}");
    assert_eq!(refused["code"], "mxv::branch::is_default");
    assert_eq!(
        refused["recovery"],
        run("mxv add --workspace triage --repo web --no-clone")
    );
    let (_, refused) = setup.json(&["add", "-w", "triage", "--repo", "web", "--pr", "8"]);
    assert_eq!(refused["code"], "mxv::pull_request::not_found");
    assert_eq!(
        refused["recovery"],
        run("mxv add --workspace triage --repo web --branch <BRANCH>")
    );
    let added = setup.done(&["add", "-w", "triage", "--repo", "web", "--pr", "7"]);
    assert_eq!(added["branch"], "triage");
    assert_eq!(added["checkouts"][1]["branch"], "login");
    assert_eq!(added["checkouts"][1]["commit"], tip.as_str());
}

const IDLE: &str = "[processes.idle]\nargv = [\"sleep\", \"60\"]\n";

/// A grant names repositories and folders, and never a branch. So a
/// workspace on another branch asks nothing new for the same permissions,
/// and asks when the branch's units need more.
#[test]
fn a_grant_covers_a_workspace_on_another_branch_until_that_branch_asks_for_more() {
    let setup = Setup::new();
    setup.push("api", "main", IDLE);
    setup.push("api", "same", &format!("{IDLE}# The same permissions.\n"));
    setup.push(
        "api",
        "more",
        &format!("{IDLE}[processes.extra]\nargv = [\"sleep\", \"60\"]\n"),
    );
    setup.done(&["new", "granted", "--repo", "api"]);
    grants::grant_all(&setup.root().join("state/mxv"));
    for (name, branch) in [("same-work", "same"), ("more-work", "more")] {
        setup.done(&["new", name, "--repo", "api", "--branch", branch]);
    }
    let waiting = setup.done(&["grant", "--list"]).to_string();
    assert!(waiting.contains("more-work"), "{waiting}");
    assert!(waiting.contains("extra"), "{waiting}");
    assert!(!waiting.contains("same-work"), "{waiting}");
    let (exit, refused) = setup.json(&["up", "-w", "more-work"]);
    assert_eq!(exit, 1, "{refused}");
    assert_eq!(refused["code"], "mxv::permissions::not_granted");
    let started = setup.json(&["up", "-w", "same-work"]);
    let stopped = setup.json(&["down", "-w", "same-work"]);
    assert_eq!(started.0, 0, "{}", started.1);
    assert_eq!(stopped.0, 0, "{}", stopped.1);
}

/// The sweep before `mxv new` runs with a start as without one: a dry run
/// names what the real run archives, and both keep the name that was given.
#[test]
fn the_sweep_before_mxv_new_names_and_archives_the_same_with_a_start() {
    let setup = Setup::new();
    let tip = setup.push("api", "login", "");
    setup.pull_request("api", 7, &tip);
    setup.done(&["new", "merged", "--repo", "api", "--no-sweep"]);
    let checkout = setup.checkout("merged", "api");
    commit(&checkout, "merged.md");
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
    let args = ["new", "next", "--repo", "api", "--pr", "7"];
    let dry = setup
        .command(&[&args[..], &["--dry-run"]].concat())
        .output()
        .unwrap();
    let said = String::from_utf8(dry.stderr).unwrap();
    assert!(
        said.contains("mxv would first archive the merged workspace merged"),
        "{said}"
    );
    let named = setup.json(&["new", "merged", "--repo", "api", "--pr", "7"]);
    assert_eq!(named.1["code"], "mxv::workspace::exists", "{}", named.1);
    assert_eq!(setup.done(&args)["branch"], "login");
    let listed = setup.done(&["list"]).to_string();
    assert!(
        listed.contains("next") && !listed.contains("merged"),
        "{listed}"
    );
}

/// The branch of the origin decides what the clone holds, and the copy of the
/// person's ignored directories stays inside it.
#[test]
fn the_copy_of_ignored_directories_never_leaves_a_clone_whose_branch_holds_a_link() {
    let setup = Setup::new();
    let outside = setup.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let work = setup.work("api");
    std::os::unix::fs::symlink(&outside, work.join("web")).unwrap();
    git(&work, &["add", "web"]);
    setup.push("api", "evil", "clone_on_new = [\".secrets/\"]\n");
    let own = setup.root().join("api");
    fs::write(own.join("mxv.toml"), "clone_on_new = [\".secrets/\"]\n").unwrap();
    fs::write(own.join(".gitignore"), "node_modules/\n.secrets/\n").unwrap();
    for dir in ["web/node_modules", ".secrets"] {
        fs::create_dir_all(own.join(dir)).unwrap();
        fs::write(own.join(dir).join("file"), "text\n").unwrap();
    }
    let new = setup.done(&["new", "triage", "--repo", "api", "--branch", "evil"]);
    assert_eq!(new["cloned"], json!([]), "{new}");
    let warning = new["clone_warning"].as_str().unwrap();
    assert!(warning.contains("web/node_modules/"), "{warning}");
    assert!(warning.contains(".secrets/"), "{warning}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    let status = git(&setup.checkout("triage", "api"), &["status", "--porcelain"]);
    assert_eq!(status, "");
}

/// Returns a setup in which the origin of `api` holds the branches `Fix` and
/// `fix`, each with a commit of its own, and the mirror holds both. The
/// workspaces `one` and `two` are on new branches of `api`.
fn with_two_names_in_one_file() -> Setup {
    let setup = Setup::new();
    setup.push("api", "Fix", "# Fix\n");
    setup.done(&["new", "one", "--repo", "api", "--no-sweep"]);
    let other = setup.push("api", "other", "# fix\n");
    let origin = setup.origin("api");
    git(&origin, &["pack-refs", "--all"]);
    let file = origin.join("packed-refs");
    let held = fs::read_to_string(&file).unwrap();
    // Without the header, git does not take the lines for sorted.
    let mut lines: Vec<&str> = held.lines().filter(|line| !line.starts_with('#')).collect();
    let added = format!("{other} refs/heads/fix");
    lines.push(&added);
    fs::write(&file, lines.join("\n") + "\n").unwrap();
    setup.done(&["new", "two", "--repo", "api", "--no-sweep"]);
    setup
}

#[test]
fn remove_works_beside_two_names_that_differ_only_in_letter_case_and_protects_a_commit() {
    let setup = with_two_names_in_one_file();
    // Each count of the unpushed commits copies the mirror's names again.
    for _ in 0..2 {
        setup.done(&["remove", "one", "--dry-run"]);
    }
    setup.done(&["remove", "one", "--yes"]);
    assert!(!setup.checkout("one", "api").exists());

    // `FIX` differs from both pushed names only in letter case.
    let checkout = setup.checkout("two", "api");
    git(&checkout, &["switch", "--quiet", "-c", "FIX"]);
    commit(&checkout, "own.md");
    for flags in [&["--yes"][..], &["--yes", "--force"]] {
        let (exit, refused) = setup.json(&[&["remove", "two"][..], flags].concat());
        assert_eq!(exit, 1, "{refused}");
        assert_eq!(
            refused["code"], "mxv::checkout::unpushed_commits",
            "{refused}"
        );
        assert_eq!(refused["fields"]["commits"], 1, "{refused}");
        assert!(checkout.join("own.md").exists());
    }
    setup.done(&["remove", "two", "--yes", "--delete-unmerged"]);
    assert!(!checkout.exists());
}

#[test]
fn archive_and_restore_keep_a_commit_beside_two_names_that_differ_only_in_letter_case() {
    let setup = with_two_names_in_one_file();
    setup.done(&["archive", "-w", "one", "--yes"]);
    let checkout = setup.checkout("two", "api");
    git(&checkout, &["switch", "--quiet", "-c", "FIX"]);
    let own = commit(&checkout, "own.md");
    setup.done(&["archive", "-w", "two", "--yes"]);
    assert!(!checkout.exists());
    setup.done(&["restore", "two", "--yes"]);
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]).trim(), own);
    assert_eq!(git(&checkout, &["branch", "--show-current"]).trim(), "FIX");
}

#[test]
fn add_works_beside_two_names_that_differ_only_in_letter_case() {
    let setup = with_two_names_in_one_file();
    setup.done(&["add", "-w", "two", "--repo", "web"]);
    setup.done(&["new", "three", "--repo", "web", "--no-sweep"]);
    setup.done(&["add", "-w", "three", "--repo", "api"]);
    for name in ["two", "three"] {
        setup.done(&["remove", name, "--yes"]);
    }
}

/// Takes the branches `names` from the origin of `api`.
fn forget(setup: &Setup, names: &[&str]) {
    let file = setup.origin("api").join("packed-refs");
    let held = fs::read_to_string(&file).unwrap();
    let left: String = held
        .lines()
        .filter(|line| {
            !names
                .iter()
                .any(|name| line.ends_with(&format!(" refs/heads/{name}")))
        })
        .map(|line| format!("{line}\n"))
        .collect();
    assert_eq!(held.lines().count(), left.lines().count() + names.len());
    fs::write(&file, left).unwrap();
}

#[test]
fn new_and_add_work_after_the_origin_lost_names_that_differ_only_in_letter_case() {
    for names in [&["Fix", "fix"][..], &["Fix"], &["fix"]] {
        let setup = with_two_names_in_one_file();
        forget(&setup, names);
        setup.done(&["new", "three", "--repo", "api", "--no-sweep"]);
        setup.done(&["new", "four", "--repo", "web", "--no-sweep"]);
        setup.done(&["add", "-w", "four", "--repo", "api"]);
        for kept in ["Fix", "fix"].iter().filter(|name| !names.contains(name)) {
            let started = setup.done(&[
                "new",
                "kept",
                "--repo",
                "api",
                "--branch",
                kept,
                "--no-sweep",
            ]);
            assert_eq!(started["branch"], *kept);
        }
        for name in ["one", "two", "three"] {
            setup.done(&["remove", name, "--yes"]);
        }
    }
}
