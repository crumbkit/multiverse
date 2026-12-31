//! End-to-end tests of workspaces with several repositories: `new` with
//! more than one `--repo`, `add`, `cd` of a checkout, and the commands that
//! cover every checkout. Each test builds two repositories, `api` and
//! `web`, each with a bare origin of its own, in a temporary directory, and
//! runs the built `mxv` binary with its own state directory and workspace
//! root there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/held_lock.rs"]
#[expect(
    dead_code,
    reason = "these tests only hold a lock, and the helper also deletes a record while it holds one"
)]
mod held_lock;
#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};

/// A temporary directory with the repositories `api` and `web`, a
/// workspace root and a state directory.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let setup = Self { dir };
        setup.repository("api");
        setup.repository("web");
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the clone `<name>` of a bare origin `<name>.git` of its own,
    /// with one commit on `main`, below `parent` in the temporary
    /// directory, and returns the clone's path.
    fn repository_in(&self, parent: &str, name: &str) -> PathBuf {
        let root = self.root().join(parent);
        let seed = root.join(format!("{name}-seed"));
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        git(
            &seed,
            &["commit", "--quiet", "--allow-empty", "-m", "Start"],
        );
        let origin = format!("{name}.git");
        let seed_name = format!("{name}-seed");
        git(&root, &["clone", "--quiet", "--bare", &seed_name, &origin]);
        fs::remove_dir_all(&seed).unwrap();
        git(&root, &["clone", "--quiet", &origin, name]);
        let clone = root.join(name);
        git(
            &clone,
            &["remote", "set-url", "origin", &format!("../{origin}")],
        );
        // As in `support::repository`: a worktree workspace shares this
        // config, and git's detached maintenance would make `mxv remove`
        // see the workspace in use.
        git(&clone, &["config", "maintenance.auto", "false"]);
        clone
    }

    /// Makes the repository `name` at the top of the temporary directory.
    fn repository(&self, name: &str) -> PathBuf {
        self.repository_in(".", name)
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args`, and returns the exit code, standard output
    /// and standard error.
    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    /// Returns the command `mxv` with `args`, a home directory, base
    /// directories and a workspace root of its own.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
    }

    fn workspace(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name)
    }

    /// Returns the text of the record of the workspace `name`.
    fn record(&self, name: &str) -> String {
        fs::read_to_string(
            self.root()
                .join("state")
                .join("mxv")
                .join("workspaces")
                .join(format!("{name}.json")),
        )
        .unwrap()
    }

    /// Creates the workspace `name` with a checkout of each of `repos`, and
    /// returns its directory.
    fn created(&self, name: &str, repos: &[&str]) -> PathBuf {
        let mut args = vec!["new", name];
        for repo in repos {
            args.extend(["--repo", repo]);
        }
        let (exit, document) = self.json(&args);
        assert_eq!(exit, 0, "{document}");
        self.workspace(name)
    }
}

/// Writes `text` to the file at `path`, as a person editing a file by hand
/// would.
fn write_text(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write by hand"
    )]
    fs::write(path, text).unwrap();
}

/// Returns the branch that the checkout at `path` has checked out.
fn branch(path: &Path) -> String {
    git(path, &["branch", "--show-current"]).trim().to_owned()
}

#[test]
fn new_with_two_repositories_makes_a_clone_of_each_on_the_workspace_branch() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    for folder in ["api", "web"] {
        let checkout = workspace.join(folder);
        assert!(checkout.join(".git").is_dir(), "{folder}");
        assert_eq!(branch(&checkout), "triage");
    }
    assert!(setup.record("triage").contains("\"version\": 4"));
    let (exit, shown) = setup.json(&["show", "triage", "--full"]);
    assert_eq!(exit, 0, "{shown}");
    let names: Vec<&str> = shown["data"][0]["checkouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|checkout| checkout["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["api", "web"], "{shown}");
}

#[test]
fn new_accepts_the_repositories_as_a_comma_list() {
    let setup = Setup::new();
    let (exit, document) =
        setup.json(&["new", "triage", "--repo", "api,web", "--dry-run", "--full"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["checkouts"].as_array().unwrap().len(),
        2,
        "{document}"
    );
}

#[test]
fn agents_md_names_the_path_and_origin_of_every_checkout() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    let agents = fs::read_to_string(workspace.join("AGENTS.md")).unwrap();
    for folder in ["api", "web"] {
        assert!(
            agents.contains(&workspace.join(folder).display().to_string()),
            "{agents}"
        );
        assert!(agents.contains(&format!("{folder}.git")), "{agents}");
    }
}

#[test]
fn two_repositories_with_one_name_are_refused_unless_as_gives_one_another_folder() {
    let setup = Setup::new();
    let other = setup.repository_in("other", "api");
    let other = other.to_str().unwrap();
    let (exit, document) = setup.json(&["new", "triage", "--repo", "api", "--repo", other]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::name_taken", "{document}");
    assert!(document.to_string().contains("--as"), "{document}");
    assert!(!setup.workspace("triage").exists());
    let (exit, document) = setup.json(&[
        "new", "triage", "--repo", "api", "--repo", other, "--as", "api-v2",
    ]);
    assert_eq!(exit, 0, "{document}");
    assert!(
        setup
            .workspace("triage")
            .join("api-v2")
            .join(".git")
            .is_dir()
    );
}

#[test]
fn an_as_before_every_repo_is_refused_as_a_usage_error() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&["new", "triage", "--as", "x", "--repo", "api"]);
    assert_eq!(exit, 2, "{stderr}");
    assert!(stderr.contains("--as \"x\""), "{stderr}");
}

#[test]
fn two_as_after_one_repo_are_refused_as_a_usage_error() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&[
        "new", "triage", "--repo", "api", "--as", "x", "--as", "y", "--repo", "web",
    ]);
    assert_eq!(exit, 2, "{stderr}");
    assert!(stderr.contains("--as \"y\""), "{stderr}");
}

#[test]
fn a_folder_that_holds_the_workspace_files_is_refused() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "triage", "--repo", "api", "--as", "mxv.toml"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::checkout::invalid_name",
        "{document}"
    );
}

#[test]
fn cd_with_a_checkout_prints_its_directory_and_an_unknown_one_lists_the_folders() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    let (exit, stdout, _) = setup.text(&["cd", "triage", "web"]);
    assert_eq!(exit, 0);
    assert_eq!(stdout.trim(), workspace.join("web").display().to_string());
    let (exit, document) = setup.json(&["cd", "triage", "docs"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::not_found", "{document}");
    assert_eq!(
        document["fields"]["checkouts"],
        serde_json::json!(["api", "web"]),
        "{document}"
    );
    let (_, _, stderr) = setup.text(&["cd", "triage", "docs"]);
    assert!(
        stderr.contains(
            "the workspace triage has no checkout in the folder \"docs\"; its folders are \"api\", \"web\""
        ),
        "{stderr}"
    );
}

#[test]
fn the_step_of_an_unknown_checkout_prints_the_folders_of_the_workspace() {
    let setup = Setup::new();
    setup.created("triage", &["api", "web"]);
    let (_, document) = setup.json(&["cd", "triage", "docs"]);
    let step = document["recovery"]["call"].as_str().unwrap();
    assert_eq!(step, "mxv status --workspace triage", "{document}");
    let words: Vec<&str> = step.split(' ').skip(1).collect();
    let (exit, stdout, stderr) = setup.text(&words);
    assert_eq!(exit, 0, "{stderr}");
    assert!(
        stdout.contains("\napi is on triage") && stdout.contains("\nweb is on triage"),
        "{stdout}"
    );
}

#[test]
fn cd_refuses_a_workspace_that_mxv_new_did_not_finish_and_prints_no_directory() {
    let setup = Setup::new();
    setup.created("triage", &["api"]);
    set_state(&setup, "triage", "creating");
    for args in [&["cd", "triage"][..], &["cd", "triage", "api"]] {
        let (exit, stdout, stderr) = setup.text(args);
        assert_eq!(exit, 1, "{args:?}: {stdout}");
        assert_eq!(stdout, "", "{args:?}");
        assert!(
            stderr.contains("mxv::workspace::creating"),
            "{args:?}: {stderr}"
        );
        assert!(stderr.contains("mxv remove triage"), "{args:?}: {stderr}");
    }
}

#[test]
fn cd_of_a_checkout_that_an_add_still_makes_says_to_run_cd_again() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let finished = setup.record("triage");
    let mut record: Value = serde_json::from_str(&finished).unwrap();
    record["checkouts"][1]["commit"] = Value::Null;
    write_text(&path, &serde_json::to_string_pretty(&record).unwrap());
    let held = held_lock::hold(&setup.root().join("state/mxv"), "triage");
    let (exit, stdout, stderr) = setup.text(&["cd", "triage", "web"]);
    assert_eq!((exit, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("mxv::workspace::busy"), "{stderr}");
    assert!(!stderr.contains("mxv add"), "{stderr}");
    // A checkout that is finished prints while the lock is held.
    let (exit, stdout, stderr) = setup.text(&["cd", "triage", "api"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(stdout.trim(), workspace.join("api").display().to_string());
    write_text(&path, &finished);
    drop(held);
    let (exit, stdout, stderr) = setup.text(&["cd", "triage", "web"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(stdout.trim(), workspace.join("web").display().to_string());
}

#[test]
fn cd_refuses_only_the_checkout_that_an_add_left_unfinished() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let mut record: Value = serde_json::from_str(&setup.record("triage")).unwrap();
    record["checkouts"][1]["commit"] = Value::Null;
    write_text(&path, &serde_json::to_string_pretty(&record).unwrap());
    let (exit, stdout, stderr) = setup.text(&["cd", "triage", "web"]);
    assert_eq!((exit, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("mxv::checkout::incomplete"), "{stderr}");
    for (args, directory) in [
        (&["cd", "triage"][..], workspace.clone()),
        (&["cd", "triage", "api"], workspace.join("api")),
    ] {
        let (exit, stdout, stderr) = setup.text(args);
        assert_eq!(exit, 0, "{args:?}: {stderr}");
        assert_eq!(stdout.trim(), directory.display().to_string());
    }
}

#[test]
fn add_puts_another_repository_into_a_workspace_on_its_branch() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    assert!(setup.record("triage").contains("\"version\": 3"));
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(branch(&workspace.join("web")), "triage");
    assert!(setup.record("triage").contains("\"version\": 4"));
    let agents = fs::read_to_string(workspace.join("AGENTS.md")).unwrap();
    assert!(agents.contains("web.git"), "{agents}");
}

#[test]
fn add_reads_the_workspace_from_the_current_directory() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    // The shared fixture repository `app` has the origin `origin.git`.
    repository(&setup.root());
    let output = setup
        .command(&["add", "--repo", "../../../app", "--json"])
        .current_dir(workspace.join("api"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(workspace.join("app").join(".git").is_dir());
}

#[test]
fn a_dry_run_of_add_changes_nothing() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    let before = setup.record("triage");
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.join("web").exists());
    assert_eq!(setup.record("triage"), before);
}

#[test]
fn add_of_a_folder_the_workspace_has_fails_with_name_taken() {
    let setup = Setup::new();
    setup.created("triage", &["api", "web"]);
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::name_taken", "{document}");
}

/// Returns the words after `mxv` of `line`, a next step that mxv printed,
/// with `value` in place of its placeholder.
fn filled<'a>(line: &'a str, value: &'a str) -> Vec<&'a str> {
    line.split(' ')
        .skip(1)
        .map(|word| if word.starts_with('<') { value } else { word })
        .collect()
}

#[test]
fn add_to_a_workspace_with_a_workspace_manifest_needs_the_next_manifest_and_installs_it() {
    let setup = Setup::new();
    let file = setup.root().join("triage.toml");
    write_text(
        &file,
        "disposable = [\"data/cache/\"]\n\n[processes.server]\nargv = [\"true\"]\n",
    );
    let (exit, document) = setup.json(&[
        "new",
        "triage",
        "--repo",
        "api",
        "--manifest",
        "triage.toml",
    ]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::needed", "{document}");
    assert_eq!(
        document["recovery"]["then"],
        serde_json::json!({
            "kind": "run",
            "call": "mxv add --workspace triage --repo web --manifest <FILE>",
        }),
        "{document}"
    );
    let line = document["recovery"]["then"]["call"].as_str().unwrap();
    assert!(!setup.workspace("triage").join("web").exists());
    let next = setup.root().join("next.toml");
    let text = "disposable = [\"api/data/cache/\", \"web/coverage/\"]\n\n[processes.server]\nargv = [\"true\"]\ncwd = \"api\"\n";
    write_text(&next, text);
    let (exit, document) = setup.json(&filled(line, "next.toml"));
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        fs::read_to_string(setup.workspace("triage").join("mxv.toml")).unwrap(),
        text
    );
    assert_eq!(fs::read_to_string(&next).unwrap(), text);
}

#[test]
fn add_refuses_a_manifest_that_refers_to_a_name_no_checkout_declares_and_keeps_the_workspace() {
    let setup = Setup::new();
    setup.created("triage", &["api"]);
    write_text(
        &setup.root().join("next.toml"),
        "[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"web-missing\"]\n",
    );
    let (exit, document) = setup.json(&[
        "add",
        "-w",
        "triage",
        "--repo",
        "web",
        "--manifest",
        "next.toml",
    ]);
    assert_eq!(exit, 1, "{document}");
    assert!(
        document["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("mxv::manifest::")),
        "{document}"
    );
    assert!(!setup.workspace("triage").join("web").exists());
    assert!(!setup.workspace("triage").join("mxv.toml").exists());
}

#[test]
fn an_add_that_stopped_partway_is_resumed_by_the_same_add_and_refuses_any_other() {
    let setup = Setup::new();
    setup.repository("docs");
    let workspace = setup.created("triage", &["api", "web"]);
    // A run killed after it wrote the record and before it finished the
    // clone leaves the checkout without a commit and its directory partial.
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let mut record: Value = serde_json::from_str(&setup.record("triage")).unwrap();
    record["checkouts"][1]["commit"] = Value::Null;
    write_text(&path, &serde_json::to_string_pretty(&record).unwrap());
    fs::remove_dir_all(workspace.join("web")).unwrap();
    fs::create_dir_all(workspace.join("web/.git/objects")).unwrap();

    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "docs"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::incomplete", "{document}");
    let resume = document["recovery"]["call"].as_str().unwrap().to_owned();
    assert_eq!(
        resume,
        format!(
            "mxv add --workspace triage --repo {} --as web",
            setup.root().join("web").display()
        ),
        "{document}"
    );
    assert!(!workspace.join("docs").exists());

    // The commands that act on the manifest refuse until the add resumes,
    // and the commands that only read or stop keep working.
    for args in [
        &["up", "-w", "triage"][..],
        &["restart", "-w", "triage"][..],
        &["clean", "triage", "--dry-run"][..],
    ] {
        let (exit, document) = setup.json(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert!(
            document.to_string().contains("mxv::checkout::incomplete"),
            "{args:?}: {document}"
        );
    }
    for args in [
        &["status", "-w", "triage"][..],
        &["show", "triage"][..],
        &["down", "-w", "triage"][..],
        &["remove", "triage", "--dry-run"][..],
    ] {
        let (exit, document) = setup.json(args);
        assert_eq!(exit, 0, "{args:?}: {document}");
    }

    let (exit, document) = setup.json(&filled(&resume, ""));
    assert_eq!(exit, 0, "{document}");
    assert_eq!(branch(&workspace.join("web")), "triage");
    let record: Value = serde_json::from_str(&setup.record("triage")).unwrap();
    assert!(record["checkouts"][1]["commit"].is_string(), "{record}");
    let agents = fs::read_to_string(workspace.join("AGENTS.md")).unwrap();
    assert!(agents.contains("`web/`"), "{agents}");
}

#[test]
fn add_refuses_a_workspace_whose_one_checkout_has_a_folder_that_cannot_be_a_prefix() {
    let setup = Setup::new();
    setup.repository("_infra");
    setup.created("solo", &["_infra"]);
    let (exit, document) = setup.json(&["add", "-w", "solo", "--repo", "api"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::checkout::invalid_name",
        "{document}"
    );
    assert_eq!(document["fields"]["folder"], "_infra", "{document}");
    assert_eq!(
        document["recovery"]["call"],
        "mxv new <NAME> --repo <PATH|ORIGIN> --as <FOLDER> --no-sweep",
        "{document}"
    );
    assert!(!setup.workspace("solo").join("api").exists());
}

#[test]
fn add_refuses_a_repository_whose_name_is_not_a_folder_name() {
    let setup = Setup::new();
    setup.repository("_infra");
    setup.created("triage", &["api"]);
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "_infra"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::checkout::invalid_name",
        "{document}"
    );
    assert!(document.to_string().contains("--as"), "{document}");
}

#[test]
fn a_merged_manifest_prefixes_each_checkouts_names_and_status_reads_them() {
    let setup = Setup::new();
    for folder in ["api", "web"] {
        write_text(
            &setup.root().join(folder).join("mxv.toml"),
            "ports = [\"http\"]\n\n[processes.server]\nargv = [\"true\"]\nports = { PORT = \"http\" }\n",
        );
        git(&setup.root().join(folder), &["add", "mxv.toml"]);
        git(
            &setup.root().join(folder),
            &["commit", "--quiet", "-m", "Manifest"],
        );
        git(
            &setup.root().join(folder),
            &["push", "--quiet", "origin", "main"],
        );
    }
    setup.created("triage", &["api", "web"]);
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(status["summary"]["manifest"], "merged", "{status}");
    assert!(status["summary"]["manifest_error"].is_null(), "{status}");
    let names: Vec<&str> = status["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"api-server"), "{status}");
    assert!(names.contains(&"web-server"), "{status}");
}

#[test]
fn names_that_clash_once_prefixed_fail_with_name_clash() {
    let setup = Setup::new();
    let other = setup.repository_in("other", "api");
    for (repo, unit) in [(setup.root().join("api"), "b-c"), (other.clone(), "c")] {
        write_text(
            &repo.join("mxv.toml"),
            &format!("[processes.{unit}]\nargv = [\"true\"]\n"),
        );
        git(&repo, &["add", "mxv.toml"]);
        git(&repo, &["commit", "--quiet", "-m", "Manifest"]);
        git(&repo, &["push", "--quiet", "origin", "main"]);
    }
    let other = other.to_str().unwrap();
    let (exit, document) = setup.json(&[
        "new", "triage", "--repo", "api", "--as", "a", "--repo", other, "--as", "a-b",
    ]);
    assert_eq!(exit, 0, "{document}");
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(
        status["summary"]["manifest_error_code"], "mxv::manifest::name_clash",
        "{status}"
    );
    assert!(
        status["summary"]["manifest_error"]
            .as_str()
            .unwrap()
            .contains("a-b-c"),
        "{status}"
    );
}

#[test]
fn show_warns_about_names_that_clash_once_prefixed() {
    let setup = Setup::new();
    let other = setup.repository_in("other", "api");
    for (repo, unit) in [(setup.root().join("api"), "b-c"), (other.clone(), "c")] {
        write_text(
            &repo.join("mxv.toml"),
            &format!("[processes.{unit}]\nargv = [\"true\"]\n"),
        );
        git(&repo, &["add", "mxv.toml"]);
        git(&repo, &["commit", "--quiet", "-m", "Manifest"]);
        git(&repo, &["push", "--quiet", "origin", "main"]);
    }
    let other = other.to_str().unwrap();
    let (exit, document) = setup.json(&[
        "new", "triage", "--repo", "api", "--as", "a", "--repo", other, "--as", "a-b",
    ]);
    assert_eq!(exit, 0, "{document}");
    let (exit, shown) = setup.json(&["show", "triage", "--full"]);
    assert_eq!(exit, 0, "{shown}");
    let warnings = shown["data"][0]["warnings"].as_str().unwrap_or_default();
    assert!(warnings.contains("a-b-c"), "{shown}");
}

#[test]
fn up_runs_each_checkouts_process_in_its_own_checkout_and_down_stops_them() {
    let setup = Setup::new();
    for folder in ["api", "web"] {
        let repo = setup.root().join(folder);
        write_text(
            &repo.join("mxv.toml"),
            "[processes.server]\nargv = [\"sh\", \"-c\", \"pwd > where.txt; exec sleep 60\"]\n",
        );
        git(&repo, &["add", "mxv.toml"]);
        git(&repo, &["commit", "--quiet", "-m", "Manifest"]);
        git(&repo, &["push", "--quiet", "origin", "main"]);
    }
    let workspace = setup.created("triage", &["api", "web"]);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    for folder in ["api", "web"] {
        let file = workspace.join(folder).join("where.txt");
        // Each run of `mxv status` takes long enough to pace the wait.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !file.is_file() && std::time::Instant::now() < deadline {
            setup.json(&["status", "-w", "triage"]);
        }
        let written = fs::read_to_string(&file).unwrap();
        assert_eq!(
            Path::new(written.trim()).canonicalize().unwrap(),
            workspace.join(folder).canonicalize().unwrap()
        );
    }
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    for name in ["api-server", "web-server"] {
        let row = status["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name}: {status}"));
        assert_eq!(row["state"], "running", "{status}");
    }
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn status_reports_a_checkout_without_its_own_git_directory_as_a_problem() {
    let setup = Setup::new();
    // The workspace root sits inside a repository, so a checkout that
    // loses its `.git` would read that repository's branch.
    git(
        &setup.root(),
        &["init", "--quiet", "--initial-branch=outer"],
    );
    let workspace = setup.created("triage", &["api", "web"]);
    fs::remove_dir_all(workspace.join("web").join(".git")).unwrap();
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    let web = &status["summary"]["checkouts"][1];
    assert_eq!(web["name"], "web", "{status}");
    assert!(web["branch"].is_null(), "{status}");
    assert!(
        web["problem"]
            .as_str()
            .unwrap()
            .contains("no .git of its own"),
        "{status}"
    );
    assert_eq!(status["summary"]["checkouts"][0]["branch"], "triage");
}

#[test]
fn status_reports_the_branch_commit_and_changes_of_every_checkout() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    write_text(&workspace.join("web").join("notes.md"), "notes");
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    let checkouts = status["summary"]["checkouts"].as_array().unwrap();
    assert_eq!(checkouts.len(), 2, "{status}");
    for (checkout, folder, changes) in [(&checkouts[0], "api", 0), (&checkouts[1], "web", 1)] {
        assert_eq!(checkout["name"], folder, "{status}");
        assert_eq!(
            checkout["path"],
            workspace.join(folder).display().to_string(),
            "{status}"
        );
        assert_eq!(checkout["branch"], "triage", "{status}");
        let commit = git(&workspace.join(folder), &["rev-parse", "HEAD"]);
        assert_eq!(checkout["commit"], commit.trim(), "{status}");
        assert_eq!(checkout["changes"], changes, "{status}");
    }
    let (exit, text, _) = setup.text(&["status", "-w", "triage"]);
    assert_eq!(exit, 0);
    assert_eq!(
        text,
        "The workspace has no manifest.\n\
         api is on triage, with no uncommitted or untracked entries.\n\
         web is on triage, with 1 uncommitted or untracked entry.\n"
    );
}

#[test]
fn status_reads_its_checkouts_at_the_same_time() {
    let setup = Setup::new();
    setup.created("triage", &["api", "web"]);
    // This git answers the status of `web` only once that of `api` has begun,
    // and the status of `api` only once that of `web` has ended, so the reads
    // end in another order than the checkouts have. It fails when it waited 5
    // seconds for the other one.
    let root = setup.root();
    let (bin, begun) = (root.join("fake-bin"), root.join("begun"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&begun).unwrap();
    let script = r#"#!/bin/sh
PATH=REAL_PATH
wait_for() {
  tries=0
  until [ -e "$1" ]; do
    tries=$((tries + 1))
    if [ "$tries" -gt 100 ]; then
      echo 'the other checkout is not being read' >&2
      exit 1
    fi
    sleep 0.05
  done
}
for word in "$@"; do
  if [ "$word" = status ]; then
    checkout=$(basename "$2")
    : >"BEGUN/$checkout"
    if [ "$checkout" = web ]; then
      wait_for "BEGUN/api"
      git "$@"
      code=$?
      : >"BEGUN/web-ended"
      exit "$code"
    fi
    wait_for "BEGUN/web-ended"
  fi
done
exec git "$@"
"#
    .replace("REAL_PATH", PATH)
    .replace("BEGUN", &begun.display().to_string());
    write_with(&bin.join("git"), &script, 0o755);
    let output = setup
        .command(&["status", "-w", "triage", "--json"])
        .env("PATH", format!("{}:{PATH}", bin.display()))
        .output()
        .unwrap();
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{status}");
    let checkouts = status["summary"]["checkouts"].as_array().unwrap();
    assert_eq!(checkouts.len(), 2, "{status}");
    for (checkout, folder) in checkouts.iter().zip(["api", "web"]) {
        assert_eq!(checkout["name"], folder, "{status}");
        assert!(checkout["problem"].is_null(), "{status}");
        assert_eq!(checkout["branch"], "triage", "{status}");
        assert_eq!(checkout["changes"], 0, "{status}");
    }
    for folder in ["api", "web"] {
        assert!(begun.join(folder).exists(), "the fake git read no {folder}");
    }
}

#[test]
fn remove_refuses_unpushed_work_in_the_second_checkout_and_names_it() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    git(
        &workspace.join("web"),
        &["commit", "--quiet", "--allow-empty", "-m", "Unpushed"],
    );
    let (exit, document) = setup.json(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::checkout::unpushed_commits",
        "{document}"
    );
    assert!(document.to_string().contains("web"), "{document}");
    assert!(workspace.join("api").is_dir());
}

#[test]
fn remove_deletes_every_checkout_of_a_clean_workspace() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api", "web"]);
    let (exit, document) = setup.json(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

/// Rewrites the record of the workspace `name` in the shape that mxv
/// wrote before this change, at version 3 with one checkout, as a record
/// that origin/main's mxv wrote. It keeps the values that `new` wrote.
fn as_written_before(setup: &Setup, name: &str) {
    let path = setup
        .root()
        .join("state")
        .join("mxv")
        .join("workspaces")
        .join(format!("{name}.json"));
    let written: Value = serde_json::from_str(&setup.record(name)).unwrap();
    let checkout = &written["checkouts"][0];
    let before = format!(
        r#"{{
  "version": 3,
  "kind": "clone",
  "id": {id},
  "name": {name},
  "path": {path},
  "checkouts": [
    {{
      "name": "api",
      "backend": "git",
      "source": {source},
      "path": {checkout_path},
      "branch": {branch},
      "base": "refs/remotes/origin/main",
      "commit": {commit},
      "mirror": {mirror}
    }}
  ]
}}"#,
        id = written["id"],
        name = written["name"],
        path = written["path"],
        source = checkout["source"],
        checkout_path = checkout["path"],
        branch = checkout["branch"],
        commit = checkout["commit"],
        mirror = checkout["mirror"],
    );
    write_text(&path, &before);
}

#[test]
fn a_record_that_the_previous_mxv_wrote_still_reads_takes_a_checkout_and_is_removed() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    as_written_before(&setup, "triage");
    let (exit, shown) = setup.json(&["show", "triage"]);
    assert_eq!(exit, 0, "{shown}");
    let (exit, stdout, _) = setup.text(&["cd", "triage", "api"]);
    assert_eq!(exit, 0);
    assert_eq!(stdout.trim(), workspace.join("api").display().to_string());
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.record("triage").contains("\"version\": 4"));
    let (exit, document) = setup.json(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

/// Sets the state of the record of the workspace `name` to `state`, as a
/// `mxv new` that stopped before its last write leaves `creating`.
fn set_state(setup: &Setup, name: &str, state: &str) {
    let path = setup
        .root()
        .join("state/mxv/workspaces")
        .join(format!("{name}.json"));
    let mut record: Value = serde_json::from_str(&setup.record(name)).unwrap();
    record["state"] = Value::from(state);
    write_text(&path, &serde_json::to_string_pretty(&record).unwrap());
}

#[test]
fn add_and_clean_refuse_a_workspace_that_mxv_new_did_not_finish() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    set_state(&setup, "triage", "creating");
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::creating", "{document}");
    assert!(!workspace.join("web").exists());
    let (exit, document) = setup.json(&["clean", "triage", "--dry-run"]);
    assert_eq!(exit, 1, "{document}");
    assert!(
        document.to_string().contains("mxv::workspace::creating"),
        "{document}"
    );
}

#[test]
fn new_of_a_name_that_mxv_new_did_not_finish_fails_with_creating_and_list_names_the_removal() {
    let setup = Setup::new();
    setup.created("triage", &["api"]);
    set_state(&setup, "triage", "creating");
    let (exit, document) = setup.json(&["new", "triage", "--repo", "api"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::creating", "{document}");
    let (exit, document) = setup.json(&["new", "triage", "--repo", "api", "--dry-run"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::creating", "{document}");
    let (exit, listed) = setup.json(&["list"]);
    assert_eq!(exit, 1, "{listed}");
    let text = listed.to_string();
    assert!(text.contains("mxv new did not finish it"), "{text}");
    assert!(text.contains("mxv remove triage"), "{text}");
}

#[test]
fn add_and_clean_run_on_a_live_workspace() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    set_state(&setup, "triage", "live");
    let (exit, document) = setup.json(&["clean", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 0, "{document}");
    assert!(workspace.join("web").exists());
}

/// Holds the lock of the workspace `name` under mxv's state directory
/// `state`, runs `command` in a thread, and waits until the command has
/// touched the workspace, which `mxv add` does after it reads the
/// workspace's record and before it takes the lock. It then runs
/// `meanwhile`, releases the lock, and returns what `command` returned.
fn meanwhile_while_locked<T: Send>(
    state: &Path,
    name: &str,
    command: impl FnOnce() -> T + Send,
    meanwhile: impl FnOnce(),
) -> T {
    let touched = state.join("runs").join(name).join(".touched");
    if touched.exists() {
        fs::remove_file(&touched).unwrap();
    }
    let held = held_lock::hold(state, name);
    std::thread::scope(|scope| {
        let waiting = scope.spawn(command);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !touched.exists() && !waiting.is_finished() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(touched.exists(), "the command never touched {name}");
        meanwhile();
        drop(held);
        waiting.join().unwrap()
    })
}

#[test]
fn an_add_that_waited_while_the_workspace_was_replaced_is_not_found_and_leaves_the_new_one() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    let state = setup.root().join("state/mxv");
    let record = state.join("workspaces/triage.json");
    let mut replacement = String::new();
    let mut before = String::new();

    let (exit, document) = meanwhile_while_locked(
        &state,
        "triage",
        || setup.json(&["add", "-w", "triage", "--repo", "web"]),
        || {
            // An `mxv archive` and then an `mxv new` of the same name leave
            // a record of the name with another stable id.
            let mut replaced: Value =
                serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
            replacement = replaced["id"].as_str().unwrap().chars().rev().collect();
            replaced["id"] = Value::from(replacement.clone());
            before = serde_json::to_string_pretty(&replaced).unwrap();
            write_text(&record, &before);
        },
    );

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::not_found", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains(&replacement), "{message}");
    assert!(!workspace.join("web").exists());
    assert_eq!(setup.record("triage"), before);
}

#[test]
fn add_of_an_origin_url_clones_it_into_a_folder_named_after_the_origin() {
    let setup = Setup::new();
    let workspace = setup.created("triage", &["api"]);
    let url = format!("file://{}", setup.root().join("web.git").display());
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", &url]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(branch(&workspace.join("web")), "triage");
    assert_eq!(
        git(&workspace.join("web"), &["remote", "get-url", "origin"]).trim(),
        url
    );
    let agents = fs::read_to_string(workspace.join("AGENTS.md")).unwrap();
    assert!(agents.contains(&url), "{agents}");
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", &url]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::name_taken", "{document}");
}

#[test]
fn the_result_of_new_names_the_manifest_of_a_checkout_made_from_an_origin() {
    let setup = Setup::new();
    let web = setup.root().join("web");
    write_text(
        &web.join("mxv.toml"),
        "[processes.server]\nargv = [\"true\"]\n",
    );
    git(&web, &["add", "mxv.toml"]);
    git(&web, &["commit", "--quiet", "-m", "Add a manifest"]);
    git(&web, &["push", "--quiet", "origin", "main"]);
    let url = format!("file://{}", setup.root().join("web.git").display());
    let (exit, document) = setup.json(&["new", "triage", "--repo", "api", "--repo", &url]);
    assert_eq!(exit, 0, "{document}");
    let row = &document["data"];
    assert_eq!(row["manifest"], "merged", "{row}");
}

/// Makes the workspace `triage` of `api`, in a folder of `bytes` bytes,
/// and `web`, and gives the folder a manifest with the postgres service
/// `db`. Returns the folder's name.
fn long_postgres_folder(setup: &Setup, bytes: usize) -> String {
    let folder = "a".repeat(bytes);
    let (exit, document) = setup.json(&[
        "new", "triage", "--repo", "api", "--as", &folder, "--repo", "web",
    ]);
    assert_eq!(exit, 0, "{document}");
    fs::write(
        setup.workspace("triage").join(&folder).join("mxv.toml"),
        "[service.db]\nkind = \"postgres\"\n",
    )
    .unwrap();
    folder
}

#[test]
fn a_prefixed_postgres_name_over_56_bytes_refuses_up_and_says_to_use_as() {
    let setup = Setup::new();
    let folder = long_postgres_folder(&setup, 54);
    let (exit, _, stderr) = setup.text(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{stderr}");
    assert!(
        stderr.contains(&format!(
            "mxv.toml of the checkout \"{folder}\": the postgres service `{folder}-db` has a merged name of 57 bytes, more than the 56 that its group role leaves within PostgreSQL's limit of 63"
        )),
        "{stderr}"
    );
    assert!(stderr.contains("mxv::manifest::invalid"), "{stderr}");
    assert!(
        stderr.contains("give the checkout a shorter folder name with `--as`"),
        "{stderr}"
    );
}

#[test]
fn a_prefixed_postgres_name_of_56_bytes_is_listed_by_show() {
    let setup = Setup::new();
    let folder = long_postgres_folder(&setup, 53);
    let (exit, document) = setup.json(&["show", "triage", "--long"]);
    assert_eq!(exit, 0, "{document}");
    assert!(
        document.to_string().contains(&format!("\"{folder}-db\"")),
        "{document}"
    );
}

#[test]
fn add_keeps_the_lines_of_a_person_in_agents_md_and_warns_when_it_finds_no_text_of_its_own() {
    let setup = Setup::new();
    setup.repository("docs");
    let agents = setup.created("triage", &["api"]).join("AGENTS.md");
    let text = fs::read_to_string(&agents).unwrap();
    write_text(&agents, &format!("Top\n{text}End\n"));
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "web"]);
    assert_eq!(exit, 0, "{document}");
    assert!(document["data"]["warnings"].is_null(), "{document}");
    let listed = fs::read_to_string(&agents).unwrap();
    assert!(listed.starts_with("Top\n# Workspace triage\n"), "{listed}");
    assert!(listed.contains("- `web/` is a clone"), "{listed}");
    assert!(
        listed.ends_with("so git does not see it.\nEnd\n"),
        "{listed}"
    );

    let mine = listed.replacen("## Commands\n", "SECRET LINE\n\n## Commands\n", 1);
    write_text(&agents, &mine);
    let (exit, document) = setup.json(&["add", "-w", "triage", "--repo", "docs"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["warnings"],
        format!(
            "mxv did not find the text that it wrote in \"{}\", so it left that file as it is, and the file does not list the new checkout \"docs\"",
            agents.display()
        ),
        "{document}"
    );
    assert!(!document.to_string().contains("SECRET LINE"), "{document}");
    assert_eq!(fs::read_to_string(&agents).unwrap(), mine);
}

/// Returns the permission bits of the file at `path`.
fn bits(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Runs `mxv` with `args` under the umask 022, and checks that it succeeds.
/// `input` is its standard input.
fn under_umask_022(setup: &Setup, args: &[&str], input: &str) {
    let mut words = vec!["-c", "umask 022; exec \"$0\" \"$@\""];
    words.push(env!("CARGO_BIN_EXE_mxv"));
    words.extend(args);
    let root = setup.root();
    let output = Command::new("/bin/sh")
        .args(&words)
        .current_dir(&root)
        .env_clear()
        .env("PATH", PATH)
        .envs(GIT_ENV.iter().copied())
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("MXV_ROOT", root.join("workspaces"))
        .stdin(input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Writes `text` to `path`, and gives the file the permission bits `mode`.
fn write_with(path: &Path, text: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    write_text(path, text);
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_copied_manifest_keeps_the_permission_bits_of_its_file_and_stays_open_to_its_owner() {
    let text = "disposable = [\"cache/\"]\n";
    for (given, kept) in [
        (0o600, 0o600),
        (0o640, 0o640),
        (0o664, 0o664),
        (0o444, 0o644),
        (0o4755, 0o755),
    ] {
        let setup = Setup::new();
        let file = setup.root().join("next.toml");
        write_with(&file, text, given);
        let named = ["--manifest", "next.toml"];
        let new = ["new", "solo", "--repo", "api"];
        under_umask_022(&setup, &[&new[..], &named].concat(), "");
        let copied = |name: &str| bits(&setup.workspace(name).join("mxv.toml"));
        assert_eq!(copied("solo"), kept, "new, {given:o}");
        let several = ["new", "several", "--repo", "api,web"];
        under_umask_022(&setup, &[&several[..], &named].concat(), "");
        assert_eq!(copied("several"), kept, "new with two, {given:o}");
        under_umask_022(&setup, &["new", "triage", "--repo", "api"], "");
        let add = ["add", "-w", "triage", "--repo", "web"];
        under_umask_022(&setup, &[&add[..], &named].concat(), "");
        assert_eq!(copied("triage"), kept, "add, {given:o}");

        let templates = setup.root().join("config/mxv/templates");
        fs::create_dir_all(&templates).unwrap();
        let origin = setup.root().join("api.git");
        let template = format!("{text}[template]\norigins = [\"{}\"]\n", origin.display());
        write_with(&templates.join("api.toml"), &template, given);
        under_umask_022(&setup, &["new", "templated", "--repo", "api"], "");
        assert_eq!(copied("templated"), kept, "template, {given:o}");
        assert_eq!(bits(&file), given);
    }
}

#[test]
fn a_manifest_from_standard_input_gets_the_bits_of_the_umask() {
    let setup = Setup::new();
    let args = ["new", "solo", "--repo", "api", "--manifest", "/dev/stdin"];
    under_umask_022(&setup, &args, "disposable = [\"cache/\"]\n");
    let manifest = setup.workspace("solo").join("mxv.toml");
    assert_eq!(bits(&manifest), 0o644);
    assert_eq!(
        fs::read_to_string(&manifest).unwrap(),
        "disposable = [\"cache/\"]\n"
    );
}
