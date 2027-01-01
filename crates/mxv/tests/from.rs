//! End-to-end tests of `mxv new --from`, which checks out a repository and
//! each one that the `[workspace]` table of its committed `mxv.toml` lists.
//!
//! Each test builds bare origins in a temporary directory, and git reaches
//! `github.com/acme/<name>` and `github.com/other/<name>` there through
//! `url.<base>.insteadOf` settings, so no test reaches the network.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write and read the files that a person and mxv write"
)]

#[path = "support/ssh.rs"]
#[expect(
    dead_code,
    reason = "these tests give an origin of their own, and the helper also names one"
)]
mod ssh;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests build origins of their own, and the helper builds one repository"
)]
mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::ssh::fake_ssh;
use crate::support::{GIT_ENV, PATH, git};

/// The words that make the workspace of these tests.
const NEW: [&str; 4] = ["new", "triage", "--from", "github.com/acme/dev"];

/// The addresses of the host whose repositories the tests build.
const ADDRESSES: [&str; 3] = [
    "ssh://git@github.com/",
    "ssh://deploy@github.com/",
    "https://github.com/",
];

/// A URL of the origin `dev` that holds a password. No `insteadOf` setting of
/// the tests rewrites it, so `git remote get-url` gives mxv the password.
const SECRET_URL: &str = "ssh://someone:s3cret@github.com/acme/dev";

struct Setup {
    dir: TempDir,
}

/// What a run of mxv gave.
struct Ran {
    exit: i32,
    document: Value,
    stderr: String,
}

impl Setup {
    /// Returns a setup whose origin `dev` lists `entries`.
    fn listing(entries: &[&str]) -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        setup.origin("acme/dev", &[("mxv.toml", &table(entries))]);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the bare origin of `github.com/<name>`, whose one commit on
    /// `main` holds `files`, and returns the commit.
    fn origin(&self, name: &str, files: &[(&str, &str)]) -> String {
        let seed = self.root().join("seeds").join(name);
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        for (path, text) in files {
            fs::write(seed.join(path), text).unwrap();
            git(&seed, &["add", path]);
        }
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "Start"];
        git(&seed, &commit);
        let bare = self.bare(name);
        fs::create_dir_all(bare.parent().unwrap()).unwrap();
        let (seed, bare) = (seed.display().to_string(), bare.display().to_string());
        git(&self.root(), &["clone", "--quiet", "--bare", &seed, &bare]);
        self.tip(name)
    }

    fn bare(&self, name: &str) -> PathBuf {
        self.root().join("origins").join(format!("{name}.git"))
    }

    fn tip(&self, name: &str) -> String {
        let tip = git(&self.bare(name), &["rev-parse", "refs/heads/main"]);
        tip.trim().to_owned()
    }

    fn command(&self, args: &[&str]) -> Command {
        let at = |name: &str| self.root().join(name);
        let origins = at("origins").display().to_string();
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
        // git sends each address that the tests use to the origins below.
        let key = format!("url.file://{origins}/.insteadOf");
        for (index, address) in ADDRESSES.iter().enumerate() {
            command = command
                .env(format!("GIT_CONFIG_KEY_{index}"), &key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), address);
        }
        command.env("GIT_CONFIG_COUNT", ADDRESSES.len().to_string())
    }

    /// Runs `command` and reads its JSON document.
    fn ran(command: Command) -> Ran {
        let output = command.output().unwrap();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("printed no JSON ({error}): {output:?}"));
        Ran {
            exit: output.status.code().unwrap(),
            document,
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn json(&self, args: &[&str]) -> Ran {
        Self::ran(self.command(args).arg("--json"))
    }

    /// Returns the whole result of `args`.
    fn done(&self, args: &[&str]) -> Value {
        let ran = self.json(&[args, &["--full"]].concat());
        assert_eq!(ran.exit, 0, "{args:?}: {}{}", ran.document, ran.stderr);
        ran.document["data"].clone()
    }

    /// Returns the refusal of `args`, whose dry run gives the same code and
    /// message, after a check that neither leaves a workspace, a directory
    /// or a clone.
    fn refused(&self, args: &[&str]) -> Value {
        let planned = self.json(&[args, &["--dry-run"]].concat());
        let ran = self.json(args);
        for run in [&planned, &ran] {
            assert_eq!(run.exit, 1, "{args:?}: {}", run.document);
            assert_eq!(run.document["code"], ran.document["code"]);
            assert_eq!(run.document["message"], ran.document["message"]);
        }
        self.assert_no_workspace();
        ran.document
    }

    fn assert_no_workspace(&self) {
        assert!(!self.root().join("mxv/triage").exists());
        assert_eq!(self.done(&["list"]), json!([]));
    }

    fn mirror(&self, name: &str) -> PathBuf {
        let mirrors = self.root().join("data/mxv/mirrors/github.com");
        mirrors.join(format!("{name}.git"))
    }

    fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    /// Returns the address that the mirror of `github.com/<name>` records.
    fn recorded(&self, name: &str) -> Option<String> {
        let config = fs::read_to_string(self.mirror(name).join("config")).unwrap();
        let line = config
            .lines()
            .find_map(|line| line.trim().strip_prefix("origin = "));
        line.map(str::to_owned)
    }

    /// Makes the workspace `name` of the `--repo` that the person gives.
    fn named(&self, name: &str, repo: &str) {
        self.done(&["new", name, "--repo", repo, "--no-sweep"]);
    }

    /// Returns the origin of the checkout `folder` of the workspace.
    fn origin_of(&self, folder: &str) -> String {
        let checkout = self.workspace().join(folder);
        let words = ["config", "--local", "remote.origin.url"];
        git(&checkout, &words).trim().to_owned()
    }
}

fn table(entries: &[&str]) -> String {
    format!("[workspace]\nrepos = {entries:?}\n")
}

/// Returns the value `key` of each checkout of the row `new`.
fn checkouts<'a>(new: &'a Value, key: &str) -> Vec<&'a str> {
    let checkouts = new["checkouts"].as_array().unwrap();
    checkouts
        .iter()
        .map(|checkout| checkout[key].as_str().unwrap())
        .collect()
}

#[test]
fn new_from_makes_every_checkout_in_the_order_listed() {
    let setup = Setup::listing(&["github.com/acme/web", "github.com/acme/auth"]);
    let web = setup.origin("acme/web", &[]);
    let auth = setup.origin("acme/auth", &[]);
    let dev = setup.tip("acme/dev");
    let new = setup.done(&NEW);
    assert_eq!(checkouts(&new, "name"), ["dev", "web", "auth"]);
    assert_eq!(checkouts(&new, "commit"), [&dev, &web, &auth]);
    assert_eq!(checkouts(&new, "branch"), ["triage"; 3]);
    assert_eq!(
        new["listed_by"],
        format!("github.com/acme/dev@{dev}:mxv.toml")
    );
    assert_eq!(new["unchecked"], Value::Null);
    for folder in ["dev", "web", "auth"] {
        assert!(setup.workspace().join(folder).join(".git").is_dir());
    }
    // The table made no workspace manifest, which mxv would trust.
    assert_eq!(new["manifest_from"], Value::Null);
    assert!(!setup.workspace().join("mxv.toml").exists());
}

#[test]
fn a_workspace_without_from_names_no_table() {
    let setup = Setup::listing(&["github.com/acme/web"]);
    let new = setup.done(&["new", "triage", "--repo", "github.com/acme/dev"]);
    assert_eq!(checkouts(&new, "name"), ["dev"]);
    assert_eq!(new["listed_by"], Value::Null);
    assert_eq!(new["unchecked"], Value::Null);
    assert_eq!(new["warnings"], Value::Null);
}

#[test]
fn new_from_does_not_follow_the_table_of_a_listed_repository() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    setup.origin(
        "acme/auth",
        &[("mxv.toml", &table(&["github.com/acme/ledger"]))],
    );
    let new = setup.done(&NEW);
    assert_eq!(checkouts(&new, "name"), ["dev", "auth"]);
}

#[test]
fn new_from_takes_a_manifest_of_the_persons_beside_the_table() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    setup.origin("acme/auth", &[]);
    let own = setup.root().join("own.toml");
    fs::write(&own, "version = 1\n").unwrap();
    let new = setup.done(&[&NEW[..], &["--manifest", "own.toml"]].concat());
    assert_eq!(new["manifest_from"], own.display().to_string());
    assert_eq!(checkouts(&new, "name"), ["dev", "auth"]);
}

#[test]
fn new_from_with_a_listed_origin_that_cannot_be_fetched_leaves_no_workspace() {
    let setup = Setup::listing(&["github.com/acme/auth", "github.com/acme/gone"]);
    setup.origin("acme/auth", &[]);
    let ran = setup.json(&NEW);
    assert_eq!(ran.exit, 1, "{}", ran.document);
    assert_eq!(ran.document["code"], "mxv::mirror::fetch_failed");
    setup.assert_no_workspace();
}

/// Returns a directory whose `git` appends its words to `log` and then runs
/// git.
fn git_that_logs(root: &Path, log: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = root.join("logging");
    fs::create_dir_all(&dir).unwrap();
    let program = dir.join("git");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nPATH={PATH}\nexec git \"$@\"\n",
        log.display()
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// The listed origins do not exist, so a dry run that asked one of them for
/// anything would fail too.
#[test]
fn a_dry_run_of_from_lists_each_origin_and_asks_only_the_first_repository() {
    let listed = ["github.com/acme/auth", "https://listed.example.invalid/a/b"];
    let setup = Setup::listing(&listed);
    let log = setup.root().join("git.log");
    let logging = git_that_logs(&setup.root(), &log);
    let command = setup
        .command(&[&NEW[..], &["--dry-run", "--full", "--json"]].concat())
        .env("PATH", format!("{}:{PATH}", logging.display()));
    let ran = Setup::ran(command);
    assert_eq!(ran.exit, 0, "{}{}", ran.document, ran.stderr);
    let new = &ran.document["data"];
    let dev = setup.tip("acme/dev");
    assert_eq!(new["unchecked"], json!(listed));
    assert_eq!(
        new["listed_by"],
        format!("github.com/acme/dev@{dev}:mxv.toml")
    );
    assert_eq!(checkouts(new, "name"), ["dev", "auth", "b"]);
    assert_eq!(checkouts(new, "base"), ["refs/remotes/origin/main", "", ""]);
    assert!(
        ran.stderr.contains(
            "mxv has not checked these: \"github.com/acme/auth\", \"https://listed.example.invalid/a/b\""
        ),
        "{}",
        ran.stderr
    );
    let calls = fs::read_to_string(&log).unwrap();
    assert!(calls.contains("github.com/acme/dev"), "{calls}");
    for other in ["acme/auth", "listed.example.invalid"] {
        assert!(!calls.contains(other), "{calls}");
    }
    assert!(setup.mirror("acme/dev").is_dir());
    assert!(!setup.mirror("acme/auth").exists());
    setup.assert_no_workspace();
}

/// A script reads the result without `--full` or `--long`.
#[test]
fn the_compact_result_of_a_dry_run_says_which_origins_are_unchecked() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    let ran = setup.json(&[&NEW[..], &["--dry-run"]].concat());
    assert_eq!(ran.exit, 0, "{}", ran.document);
    assert_eq!(
        ran.document["data"]["unchecked"],
        json!(["github.com/acme/auth"])
    );
}

#[test]
fn from_reads_the_origins_table_and_not_an_edited_one_and_prints_no_password() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    setup.origin("acme/auth", &[]);
    let root = setup.root();
    let bare = setup.bare("acme/dev");
    let from = bare.display().to_string();
    git(&root, &["clone", "--quiet", &from, "dev"]);
    let dev = root.join("dev");
    git(&dev, &["remote", "set-url", "origin", SECRET_URL]);
    fs::write(dev.join("mxv.toml"), table(&["github.com/acme/edited"])).unwrap();
    let ssh = fake_ssh(&root, &bare);
    let commit = setup.tip("acme/dev");
    for run in [&["--dry-run"][..], &[]] {
        let args = ["new", "triage", "--from", "dev", "--full", "--json"];
        let command = setup
            .command(&[&args[..], run].concat())
            .env("GIT_SSH_COMMAND", ssh.command("accept"));
        let ran = Setup::ran(command);
        assert_eq!(ran.exit, 0, "{}{}", ran.document, ran.stderr);
        let new = &ran.document["data"];
        assert_eq!(checkouts(new, "name"), ["dev", "auth"]);
        assert_eq!(
            new["listed_by"],
            format!("ssh://someone@github.com/acme/dev@{commit}:mxv.toml")
        );
        let printed = format!("{}{}", ran.document, ran.stderr);
        assert!(!printed.contains("s3cret"), "{printed}");
    }
    // git gave the password to ssh, so mxv held it and left it out.
    assert!(ssh.logged().contains("s3cret"), "{}", ssh.logged());
}

#[test]
fn a_repository_that_lists_none_is_refused_with_its_commit_and_the_command_without_from() {
    for (file, lacks) in [
        ("version = 1\n", "has no `[workspace]` table in"),
        (
            "[workspace]\nrepos = []\n",
            "lists no repository in the `[workspace]` table of",
        ),
    ] {
        let setup = Setup {
            dir: tempfile::tempdir().unwrap(),
        };
        let commit = setup.origin("acme/dev", &[("mxv.toml", file)]);
        let refused = setup.refused(&NEW);
        assert_eq!(refused["code"], "mxv::new::no_workspace_table");
        assert_eq!(
            refused["message"],
            format!(
                "\"github.com/acme/dev\" {lacks} its mxv.toml at {commit}, so `--from` has no repositories to add"
            )
        );
        assert_eq!(refused["fields"]["commit"], commit);
        assert_eq!(
            refused["recovery"],
            json!({
                "kind": "run",
                "call": "mxv new triage --repo github.com/acme/dev --no-sweep",
            })
        );
        let new = setup.done(&["new", "triage", "--repo", "github.com/acme/dev"]);
        assert_eq!(checkouts(&new, "name"), ["dev"]);
    }
}

#[test]
fn a_refused_entry_names_the_file_and_the_line_and_none_of_the_entry() {
    let setup = Setup::listing(&["https://hidden:s3cret@github.com/acme/auth"]);
    let commit = setup.tip("acme/dev");
    let refused = setup.refused(&NEW);
    assert_eq!(refused["code"], "mxv::manifest::invalid");
    assert_eq!(refused["fields"]["line"], 2);
    assert_eq!(
        refused["fields"]["path"],
        format!("github.com/acme/dev@{commit}:mxv.toml")
    );
    let printed = refused.to_string();
    assert!(
        !printed.contains("hidden") && !printed.contains("s3cret"),
        "{printed}"
    );
}

#[test]
fn a_listed_origin_is_fetched_from_the_recorded_address_and_leaves_it() {
    let setup = Setup::listing(&["https://github.com/acme/auth"]);
    setup.origin("acme/auth", &[]);
    let chosen = "ssh://deploy@github.com/acme/auth";
    setup.named("first", chosen);
    assert_eq!(setup.recorded("acme/auth").as_deref(), Some(chosen));
    setup.done(&NEW);
    assert_eq!(setup.origin_of("auth"), chosen);
    assert_eq!(setup.recorded("acme/auth").as_deref(), Some(chosen));
}

#[test]
fn a_listed_origin_without_a_recorded_address_records_none_and_the_persons_short_form_does() {
    let listed = "https://github.com/acme/auth";
    let setup = Setup::listing(&[listed]);
    setup.origin("acme/auth", &[]);
    setup.done(&NEW);
    assert_eq!(setup.origin_of("auth"), listed);
    assert_eq!(setup.recorded("acme/auth"), None);
    setup.named("later", "github.com/acme/auth");
    assert_eq!(
        setup.recorded("acme/auth").as_deref(),
        Some("ssh://git@github.com/acme/auth")
    );
}

#[test]
fn the_url_of_from_is_recorded_as_the_url_of_repo_is() {
    for flag in ["--repo", "--from"] {
        let setup = Setup::listing(&["github.com/acme/auth"]);
        setup.origin("acme/auth", &[]);
        setup.named("first", "https://github.com/acme/dev");
        let chosen = "ssh://deploy@github.com/acme/dev";
        setup.done(&["new", "triage", flag, chosen]);
        assert_eq!(
            setup.recorded("acme/dev").as_deref(),
            Some(chosen),
            "{flag}"
        );
        assert_eq!(setup.origin_of("dev"), chosen, "{flag}");
    }
}

/// The person runs the step, so it gives no URL of the table after `--repo`.
#[test]
fn the_step_for_a_folder_gives_listed_origins_in_the_short_form() {
    let setup = Setup::listing(&[
        "https://github.com/acme/auth",
        "https://github.com/other/auth",
    ]);
    setup.origin("acme/auth", &[]);
    setup.origin("other/auth", &[]);
    let chosen = "ssh://deploy@github.com/other/auth";
    setup.named("first", chosen);
    let ran = setup.json(&[&NEW[..], &["--no-sweep"]].concat());
    let step = "mxv new triage --repo github.com/acme/dev --repo github.com/acme/auth --repo github.com/other/auth --as <FOLDER> --no-sweep";
    assert_eq!(ran.document["recovery"]["call"], step, "{}", ran.document);
    let followed = step.replace("<FOLDER>", "sso");
    let words: Vec<&str> = followed.split(' ').skip(1).collect();
    setup.done(&words);
    assert_eq!(setup.origin_of("sso"), chosen);
    assert_eq!(setup.recorded("other/auth").as_deref(), Some(chosen));
}

#[test]
fn the_step_for_a_folder_leaves_an_origin_without_a_short_form_to_the_caller() {
    let setup = Setup::listing(&[
        "github.com/acme/auth",
        "ssh://git@git.example.invalid:2222/acme/auth",
    ]);
    let refused = setup.refused(&NEW);
    assert_eq!(
        refused["recovery"]["call"],
        "mxv new triage --repo github.com/acme/dev --repo github.com/acme/auth --repo <PATH|ORIGIN> --as <FOLDER> --no-sweep"
    );
}

/// The refusal comes before mxv asks a listed origin for anything, and its
/// step names each repository, because `--from` takes no `--as`.
#[test]
fn two_repositories_with_one_name_are_refused_before_any_clone_and_the_step_gives_a_folder() {
    let setup = Setup::listing(&["github.com/acme/auth", "github.com/other/auth"]);
    setup.origin("acme/auth", &[]);
    setup.origin("other/auth", &[]);
    let refused = setup.refused(&NEW);
    assert_eq!(refused["code"], "mxv::checkout::name_taken");
    let step = "mxv new triage --repo github.com/acme/dev --repo github.com/acme/auth --repo github.com/other/auth --as <FOLDER> --no-sweep";
    assert_eq!(refused["recovery"], json!({"kind": "run", "call": step}));
    assert!(!setup.mirror("acme/auth").exists());
    let words: Vec<&str> = step
        .split(' ')
        .skip(1)
        .map(|word| if word == "<FOLDER>" { "sso" } else { word })
        .collect();
    let new = setup.done(&words);
    assert_eq!(checkouts(&new, "name"), ["dev", "auth", "sso"]);
}

/// mxv refuses the first repository whose folder is taken, so the step gives
/// that one another folder.
#[test]
fn the_step_for_three_repositories_with_one_name_is_about_the_refused_one() {
    let setup = Setup::listing(&[
        "github.com/one/auth",
        "github.com/two/auth",
        "github.com/three/auth",
    ]);
    let refused = setup.refused(&NEW);
    assert_eq!(refused["fields"]["repository"], "github.com/two/auth");
    assert_eq!(
        refused["recovery"]["call"],
        "mxv new triage --repo github.com/acme/dev --repo github.com/one/auth --repo github.com/two/auth --as <FOLDER> --repo github.com/three/auth --no-sweep"
    );
}

/// The folder `Dev` of the person's repository is no folder name, and the
/// listed `dev` has the same name but for letter case.
#[test]
fn the_step_for_a_refused_from_path_is_about_that_path() {
    let setup = Setup::listing(&["github.com/other/dev"]);
    let bare = setup.bare("acme/dev").display().to_string();
    git(&setup.root(), &["clone", "--quiet", &bare, "Dev"]);
    let refused = setup.refused(&["new", "triage", "--from", "Dev"]);
    assert_eq!(refused["code"], "mxv::checkout::invalid_name");
    assert_eq!(
        refused["recovery"]["call"],
        "mxv new triage --repo Dev --as <FOLDER> --repo github.com/other/dev --no-sweep"
    );
}

#[test]
fn a_name_that_is_no_folder_name_is_refused_before_any_clone() {
    let setup = Setup::listing(&["github.com/acme/_infra"]);
    let refused = setup.refused(&NEW);
    assert_eq!(refused["code"], "mxv::checkout::invalid_name");
    assert_eq!(
        refused["recovery"]["call"],
        "mxv new triage --repo github.com/acme/dev --repo github.com/acme/_infra --as <FOLDER> --no-sweep"
    );
}

#[test]
fn a_name_that_a_workspace_holds_is_refused_before_the_table_is_read() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    setup.origin("acme/auth", &[]);
    setup.done(&NEW);
    fs::remove_dir_all(setup.bare("acme/dev")).unwrap();
    let ran = setup.json(&[&NEW[..], &["--no-sweep"]].concat());
    assert_eq!(ran.exit, 1, "{}", ran.document);
    assert_eq!(ran.document["code"], "mxv::workspace::exists");
}

#[test]
fn from_stands_in_place_of_each_flag_that_names_a_repository() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    for words in [
        &["--repo", "web"][..],
        &["--as", "web"],
        &["--branch", "login"],
        &["--pr", "7"],
    ] {
        let args = [&NEW[..], words].concat();
        let output = setup.command(&args).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{words:?}: {stderr}");
        assert!(
            stderr.contains("cannot be used with"),
            "{words:?}: {stderr}"
        );
    }
    let output = setup.command(&["new", "triage"]).output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--repo <PATH|ORIGIN>"), "{stderr}");
}

/// The table gives a listed repository no trust: `remove --yes` keeps a path
/// that only its own `mxv.toml` declares disposable.
#[test]
fn a_path_that_only_a_listed_repository_declares_disposable_stays_after_remove_yes() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    setup.origin(
        "acme/auth",
        &[
            ("mxv.toml", "disposable = [\"data/\"]\n"),
            (".gitignore", "data/\n"),
        ],
    );
    setup.done(&NEW);
    let data = setup.workspace().join("auth/data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("kept"), "mine\n").unwrap();
    let ran = setup.json(&["remove", "triage", "--yes"]);
    assert_eq!(ran.exit, 1, "{}", ran.document);
    assert_eq!(ran.document["code"], "mxv::workspace::ignored_files");
    assert!(data.join("kept").is_file());
}

#[test]
fn a_unit_of_a_listed_repository_reading_a_secret_waits_for_a_persons_grant() {
    let setup = Setup::listing(&["github.com/acme/auth"]);
    let unit = "[processes.api]\nargv = [\"sleep\", \"60\"]\nstarmap = \"secret.toml\"\n";
    let secret = "[variables.API_SECRET]\npurpose = \"Secret.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://acme/api/secret\" }\n";
    setup.origin("acme/auth", &[("mxv.toml", unit), ("secret.toml", secret)]);
    setup.done(&NEW);
    let ran = setup.json(&["up", "-w", "triage"]);
    assert_eq!(ran.exit, 1, "{}", ran.document);
    assert_eq!(
        ran.document["failures"][0]["code"], "mxv::secret::not_granted",
        "{}",
        ran.document
    );
}
