//! End-to-end tests of the next step of `mxv::checkout::incomplete`, for
//! each state in which `mxv add` can leave a checkout unfinished. Each test
//! stops a real `mxv add` with a `git` that kills mxv when it starts the
//! clone, reads the step that the next refusal prints, and runs it from
//! outside the workspace. git reaches the origins `github.com/acme/<name>`
//! in a temporary directory through `url.<base>.insteadOf`, so no test
//! reaches the network.

#![cfg(test)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests make their origins with their files in one commit, and the helper also makes an empty one"
)]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};

/// The URL that a mirror records for the origin `github.com/acme/auth`.
const AUTH: &str = "ssh://git@github.com/acme/auth";

/// The first workspace manifest, with a path relative to the one checkout.
const FIRST: &str = "disposable = [\"cache/\"]\n";

/// The workspace manifest of two checkouts, which each `--manifest <FILE>`
/// of a step gets.
const NEXT: &str = "disposable = [\"inbox/cache/\"]\n";

/// A temporary directory with the origins `inbox`, which needs `auth`,
/// `auth` and `docs`, a workspace root and base directories of its own.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let root = setup.root();
        setup.origin(
            "inbox",
            "[needs.auth]\nrepo = \"github.com/acme/auth\"\nfrom = \"api\"\n",
        );
        setup.origin("auth", "");
        setup.origin("docs", "");
        write_text(&root.join("first.toml"), FIRST);
        write_text(&root.join("next.toml"), NEXT);
        write_text(
            &root.join("stop/git"),
            &format!(
                "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = clone ]; then\n    kill -9 $PPID\n    exit 1\n  fi\ndone\nPATH={PATH}\nexec git \"$@\"\n"
            ),
        );
        make_executable(&root.join("stop/git"));
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the bare origin `name` with `manifest` as its `mxv.toml`.
    fn origin(&self, name: &str, manifest: &str) {
        let root = self.root();
        let seed = root.join(format!("{name}-seed"));
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        write_text(&seed.join("mxv.toml"), manifest);
        git(&seed, &["add", "mxv.toml"]);
        git(&seed, &["commit", "--quiet", "-m", "Start"]);
        let bare = format!("origins/{name}.git");
        git(
            &root,
            &["clone", "--quiet", "--bare", &format!("{name}-seed"), &bare],
        );
    }

    /// Clones the origin `auth` to a repository of the person's, and
    /// returns its directory.
    fn repository(&self) -> PathBuf {
        let root = self.root();
        git(&root, &["clone", "--quiet", "origins/auth.git", "auth"]);
        root.join("auth")
    }

    /// Returns the command `mxv` with `args` in the temporary directory,
    /// which is outside the workspace, with `path` as its `PATH`.
    fn command(&self, args: &[&str], path: &str) -> Command {
        let root = self.root();
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", path)
            .envs(GIT_ENV.iter().copied())
            .env("GIT_CONFIG_COUNT", "1")
            .env(
                "GIT_CONFIG_KEY_0",
                format!("url.file://{}/origins/.insteadOf", root.display()),
            )
            .env("GIT_CONFIG_VALUE_0", "ssh://git@github.com/acme/")
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args, PATH).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("printed no JSON ({error}): {output:?}"));
        (output.status.code().unwrap(), document)
    }

    /// Creates the workspace `triage` with `args` after its name.
    fn created(&self, args: &[&str]) {
        let (exit, document) = self.json(&[&["new", "triage"][..], args].concat());
        assert_eq!(exit, 0, "{document}");
    }

    /// Runs `mxv add` to the workspace with `args`, and kills it when it
    /// starts to clone.
    fn stopped(&self, args: &[&str]) {
        let path = format!("{}:{PATH}", self.root().join("stop").display());
        let args = [&["add", "-w", "triage"][..], args].concat();
        let output = self.command(&args, &path).output().unwrap();
        assert_eq!(output.status.code(), None, "{args:?}: {output:?}");
    }

    /// Returns the step that `mxv up` prints for the unfinished checkout,
    /// after a check that another `mxv add` prints the same one.
    fn step(&self) -> Value {
        let (exit, document) = self.json(&["up", "-w", "triage"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], "mxv::checkout::incomplete", "{document}");
        if document["recovery"].to_string().contains("--branch") {
            assert!(document.get("alternatives").is_none(), "{document}");
        } else {
            // The record cannot say whether the first run had `--branch triage`.
            let other = &document["alternatives"][0];
            let text = other["repair"].as_str().unwrap();
            assert!(
                text.starts_with("check that the first run had `--branch triage`"),
                "{text}"
            );
            let line = other["then"]["call"].as_str().unwrap();
            assert!(line.contains(" --branch triage"), "{line}");
        }
        let other = [
            "add",
            "-w",
            "triage",
            "--repo",
            "github.com/acme/docs",
            "--as",
            "other",
        ];
        let (exit, added) = self.json(&other);
        assert_eq!(exit, 1, "{added}");
        assert_eq!(added["recovery"], document["recovery"], "{added}");
        document["recovery"].clone()
    }

    /// Runs `line`, a step that mxv printed, with each pair of `values` in
    /// place of a placeholder, and checks that it finishes the checkout.
    fn resumes(&self, line: &str, values: &[(&str, &str)]) {
        let words: Vec<&str> = line
            .split(' ')
            .skip(1)
            .map(|word| {
                values
                    .iter()
                    .find_map(|(name, value)| (*name == word).then_some(*value))
                    .unwrap_or(word)
            })
            .collect();
        let (exit, document) = self.json(&words);
        assert_eq!(exit, 0, "{words:?}: {document}");
    }

    /// Checks that each checkout of the workspace is finished, and that
    /// they are `folders`.
    fn holds(&self, folders: &[&str]) {
        let record: Value = serde_json::from_str(&self.record()).unwrap();
        let checkouts = record["checkouts"].as_array().unwrap();
        let names: Vec<&str> = checkouts
            .iter()
            .map(|checkout| checkout["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, folders);
        for checkout in checkouts {
            assert!(checkout["commit"].is_string(), "{record}");
            let path = Path::new(checkout["path"].as_str().unwrap());
            assert_eq!(git(path, &["branch", "--show-current"]).trim(), "triage");
        }
    }

    /// Returns the text of the workspace's record.
    fn record(&self) -> String {
        read_text(&self.record_file()).unwrap()
    }

    fn record_file(&self) -> PathBuf {
        self.root().join("state/mxv/workspaces/triage.json")
    }

    /// Returns the text of the workspace manifest, or `None` without one.
    fn manifest(&self) -> Option<String> {
        read_text(&self.manifest_file())
    }

    fn manifest_file(&self) -> PathBuf {
        self.root().join("workspaces/triage/mxv.toml")
    }

    /// Returns the mirror of the origin `github.com/acme/auth`.
    fn mirror(&self) -> PathBuf {
        self.root()
            .join("data/mxv/mirrors/github.com/acme/auth.git")
    }

    /// Returns the `after` step that writes the workspace manifest of two
    /// checkouts and then runs `line`.
    fn after_manifest(&self, line: &str) -> Value {
        let manifest = self.manifest_file();
        serde_json::json!({
            "kind": "after",
            "repair": format!("write the workspace manifest that the workspace reads once it has two checkouts, in a file outside every git repository and outside the workspaces' root, with each path relative to the workspace's directory, such as `cwd = \"<FOLDER>\"` for a process that ran at the root of the checkout in the folder \"inbox\"; mxv replaces \"{}\" with a copy of it and leaves your file as it is", manifest.display()),
            "then": {"kind": "run", "call": line},
        })
    }
}

/// Writes `text` to the file at `path`, as a person editing a file by hand
/// would.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file, and its directory, that a person would write by hand"
)]
fn write_text(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Returns the text of the file at `path`, or `None` when it is missing.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads a file that mxv wrote"
)]
fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Moves the directory `from` to `to`, as a person would.
#[expect(
    clippy::disallowed_methods,
    reason = "the test moves a repository that a person would move by hand"
)]
fn move_to(from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Returns the step that runs `line` with no repair before it.
fn run(line: &str) -> Value {
    serde_json::json!({"kind": "run", "call": line})
}

const INBOX: &[&str] = &["--repo", "github.com/acme/inbox"];
const INBOX_AND_DOCS: &[&str] = &[
    "--repo",
    "github.com/acme/inbox",
    "--repo",
    "github.com/acme/docs",
];
const WITH_FIRST: &[&str] = &["--manifest", "first.toml"];

#[test]
fn a_stopped_add_to_one_checkout_with_a_workspace_manifest_asks_for_the_next_manifest() {
    // The mirror records an address only for the `--repo` of the caller.
    let short = "github.com/acme/auth";
    for (gave, repo) in [(&["--repo", short][..], AUTH), (&["--needed"], short)] {
        let line = format!("mxv add --workspace triage --repo {repo} --as auth --manifest <FILE>");
        let setup = Setup::new();
        setup.created(&[INBOX, WITH_FIRST].concat());
        setup.stopped(&[gave, &["--manifest", "next.toml"]].concat());
        assert_eq!(setup.manifest().as_deref(), Some(FIRST), "{gave:?}");

        assert_eq!(setup.step(), setup.after_manifest(&line), "{gave:?}");

        setup.resumes(&line, &[("<FILE>", "next.toml")]);
        setup.holds(&["inbox", "auth"]);
        assert_eq!(setup.manifest().as_deref(), Some(NEXT), "{gave:?}");
    }
}

#[test]
fn a_stopped_add_of_a_local_repository_asks_for_the_next_manifest_only_when_one_is_there() {
    let setup = Setup::new();
    let repository = setup.repository();
    let line = format!(
        "mxv add --workspace triage --repo {} --as auth",
        repository.display()
    );
    setup.created(INBOX);
    setup.stopped(&["--repo", "auth"]);
    assert_eq!(setup.step(), run(&line));
    setup.resumes(&line, &[]);
    setup.holds(&["inbox", "auth"]);

    let setup = Setup::new();
    let repository = setup.repository();
    let line = format!(
        "mxv add --workspace triage --repo {} --as auth --manifest <FILE>",
        repository.display()
    );
    setup.created(&[INBOX, WITH_FIRST].concat());
    setup.stopped(&["--repo", "auth", "--manifest", "next.toml"]);
    assert_eq!(setup.step(), setup.after_manifest(&line));
    setup.resumes(&line, &[("<FILE>", "next.toml")]);
    setup.holds(&["inbox", "auth"]);
    assert_eq!(setup.manifest().as_deref(), Some(NEXT));
}

#[test]
fn a_stopped_add_to_two_checkouts_is_resumed_without_a_manifest_and_keeps_the_one_that_is_there() {
    let line = format!("mxv add --workspace triage --repo {AUTH} --as auth");
    for (new, add, kept) in [
        (&[][..], &[][..], None),
        (WITH_FIRST, &[], Some(FIRST)),
        // The record holds no `--manifest`, so the step cannot repeat it.
        (WITH_FIRST, &["--manifest", "next.toml"], Some(FIRST)),
    ] {
        let setup = Setup::new();
        setup.created(&[INBOX_AND_DOCS, new].concat());
        setup.stopped(&[&["--repo", "github.com/acme/auth"][..], add].concat());

        assert_eq!(setup.step(), run(&line), "{new:?} {add:?}");

        setup.resumes(&line, &[]);
        setup.holds(&["inbox", "docs", "auth"]);
        assert_eq!(setup.manifest().as_deref(), kept, "{new:?} {add:?}");
    }
}

#[test]
fn a_stopped_add_with_the_first_manifest_of_a_workspace_is_resumed_without_it() {
    let setup = Setup::new();
    setup.created(INBOX);
    setup.stopped(&["--repo", "github.com/acme/auth", "--manifest", "next.toml"]);
    let line = format!("mxv add --workspace triage --repo {AUTH} --as auth");

    // The record holds no `--manifest`, so the step cannot repeat it.
    assert_eq!(setup.step(), run(&line));

    setup.resumes(&line, &[]);
    setup.holds(&["inbox", "auth"]);
    assert_eq!(setup.manifest(), None);
}

#[test]
fn a_stopped_add_that_already_wrote_its_manifest_asks_for_it() {
    let setup = Setup::new();
    setup.created(INBOX);
    setup.stopped(&["--repo", "github.com/acme/auth", "--manifest", "next.toml"]);
    // mxv writes the manifest right before the record, so a run that stops
    // between them leaves the file beside a checkout without a commit.
    write_text(&setup.manifest_file(), NEXT);
    let line = format!("mxv add --workspace triage --repo {AUTH} --as auth --manifest <FILE>");

    assert_eq!(setup.step(), setup.after_manifest(&line));

    setup.resumes(&line, &[("<FILE>", "next.toml")]);
    setup.holds(&["inbox", "auth"]);
}

#[test]
fn a_stopped_add_whose_origin_mxv_does_not_know_leaves_the_caller_the_repository() {
    let setup = Setup::new();
    setup.created(&[INBOX, WITH_FIRST].concat());
    setup.stopped(&["--repo", "github.com/acme/auth", "--manifest", "next.toml"]);
    let line = "mxv add --workspace triage --repo <PATH|ORIGIN> --as auth --manifest <FILE>";
    fs::remove_dir_all(setup.mirror()).unwrap();

    assert_eq!(setup.step(), setup.after_manifest(line));

    let origin = "github.com/acme/auth";
    setup.resumes(line, &[("<PATH|ORIGIN>", origin), ("<FILE>", "next.toml")]);
    setup.holds(&["inbox", "auth"]);
}

#[test]
fn a_mirror_that_records_another_repository_leaves_the_caller_the_repository() {
    let setup = Setup::new();
    setup.created(INBOX);
    setup.stopped(&["--repo", "github.com/acme/auth"]);
    let mirror = setup.mirror();
    let listed = git(&mirror, &["config", "--local", "--list"]);
    let line = listed.lines().find(|line| line.ends_with(AUTH)).unwrap();
    let key = line.split_once('=').unwrap().0;
    let known = format!("mxv add --workspace triage --repo {AUTH} --as auth");
    assert_eq!(setup.step(), run(&known));
    for origin in [
        "https://github.com/other/auth",
        "https://github.com/other/a%20b",
        "file:///srv/other",
        // Its mirror's path is the end of the path of the other mirror.
        "ssh://git@acme/auth",
    ] {
        git(&mirror, &["config", key, origin]);
        assert_eq!(
            setup.step(),
            run("mxv add --workspace triage --repo <PATH|ORIGIN> --as auth"),
            "{origin}"
        );
    }
}

#[test]
fn a_stopped_add_of_a_file_origin_names_its_url() {
    let setup = Setup::new();
    let origin = format!("file://{}/origins/auth.git", setup.root().display());
    setup.created(INBOX);
    setup.stopped(&["--repo", &origin]);
    let line = format!("mxv add --workspace triage --repo {origin} --as auth");

    assert_eq!(setup.step(), run(&line));

    setup.resumes(&line, &[]);
    setup.holds(&["inbox", "auth"]);
}

#[test]
fn a_stopped_add_of_a_local_repository_that_is_gone_says_to_put_it_back() {
    let setup = Setup::new();
    let repository = setup.repository();
    setup.created(INBOX);
    setup.stopped(&["--repo", "auth"]);
    let moved = setup.root().join("moved");
    move_to(&repository, &moved);
    let line = format!(
        "mxv add --workspace triage --repo {} --as auth",
        repository.display()
    );

    assert_eq!(
        setup.step(),
        serde_json::json!({
            "kind": "after",
            "repair": format!("put the repository \"{}\" back, because mxv resumes the checkout only from there", repository.display()),
            "then": {"kind": "run", "call": line},
        })
    );

    move_to(&moved, &repository);
    setup.resumes(&line, &[]);
    setup.holds(&["inbox", "auth"]);
}

#[test]
fn an_only_checkout_without_a_commit_is_resumed_without_a_manifest() {
    let setup = Setup::new();
    setup.created(&[INBOX, WITH_FIRST].concat());
    // mxv keeps no such record live, so the test edits it.
    let mut record: Value = serde_json::from_str(&setup.record()).unwrap();
    record["checkouts"][0]["commit"] = Value::Null;
    write_text(&setup.record_file(), &record.to_string());
    let line = "mxv add --workspace triage --repo ssh://git@github.com/acme/inbox --as inbox";

    assert_eq!(setup.step(), run(line));

    setup.resumes(line, &[]);
    setup.holds(&["inbox"]);
    assert_eq!(setup.manifest().as_deref(), Some(FIRST));
}

#[test]
fn two_unfinished_checkouts_are_resumed_one_after_the_other() {
    let setup = Setup::new();
    setup.created(&[INBOX_AND_DOCS, WITH_FIRST].concat());
    setup.stopped(&["--repo", "github.com/acme/auth"]);
    // No mxv adds beside an unfinished checkout, so the test edits the
    // record to hold two.
    let mut record: Value = serde_json::from_str(&setup.record()).unwrap();
    record["checkouts"][1]["commit"] = Value::Null;
    write_text(&setup.record_file(), &record.to_string());
    fs::remove_dir_all(setup.root().join("workspaces/triage/docs")).unwrap();

    // The other unfinished checkout stays while the first is resumed, so the
    // workspace has two checkouts and needs no manifest.
    let docs = "mxv add --workspace triage --repo ssh://git@github.com/acme/docs --as docs";
    assert_eq!(setup.step(), run(docs));
    setup.resumes(docs, &[]);
    let auth = format!("mxv add --workspace triage --repo {AUTH} --as auth");
    assert_eq!(setup.step(), run(&auth));
    setup.resumes(&auth, &[]);
    setup.holds(&["inbox", "docs", "auth"]);
}

/// Pushes a commit to the branch `branch` of the origin `auth`, and returns
/// the commit.
fn pushed(setup: &Setup, branch: &str) -> String {
    let work = setup.root().join("auth-seed");
    git(&work, &["checkout", "--quiet", "--detach"]);
    git(&work, &["commit", "--quiet", "--allow-empty", "-m", "Work"]);
    let origin = setup.root().join("origins/auth.git").display().to_string();
    let target = format!("HEAD:refs/heads/{branch}");
    git(&work, &["push", "--quiet", &origin, &target]);
    git(&work, &["rev-parse", "HEAD"]).trim().to_owned()
}

/// Checks that the checkout `auth` is on `branch` at `commit` and tracks it.
fn tracks(setup: &Setup, branch: &str, commit: &str) {
    let checkout = setup.root().join("workspaces/triage/auth");
    assert_eq!(git(&checkout, &["branch", "--show-current"]).trim(), branch);
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]).trim(), commit);
    let key = format!("branch.{branch}.merge");
    assert_eq!(
        git(&checkout, &["config", &key]).trim(),
        format!("refs/heads/{branch}")
    );
}

#[test]
fn a_stopped_add_on_a_branch_of_the_origin_is_resumed_on_that_branch() {
    let setup = Setup::new();
    let commit = pushed(&setup, "login");
    setup.created(INBOX);
    setup.stopped(&["--repo", "github.com/acme/auth", "--branch", "login"]);
    let line = format!("mxv add --workspace triage --repo {AUTH} --as auth --branch login");
    assert_eq!(setup.step(), run(&line));
    setup.resumes(&line, &[]);
    tracks(&setup, "login", &commit);
}

#[test]
fn a_stopped_add_on_a_branch_with_the_workspaces_name_is_resumed_with_the_other_step() {
    let setup = Setup::new();
    let commit = pushed(&setup, "triage");
    setup.created(INBOX);
    setup.stopped(&["--repo", "github.com/acme/auth", "--branch", "triage"]);
    let line = format!("mxv add --workspace triage --repo {AUTH} --as auth");
    assert_eq!(setup.step(), run(&line));
    setup.resumes(&format!("{line} --branch triage"), &[]);
    tracks(&setup, "triage", &commit);
}
