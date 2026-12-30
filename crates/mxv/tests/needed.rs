//! End-to-end tests of `mxv add --needed`, `mxv needs -w` and the
//! `checkout` and `endpoints` columns of `mxv status`. Each test builds bare
//! origins in a temporary directory, and git reaches each origin
//! `github.com/acme/<name>` and `github.com/other/<name>` there through
//! `url.<base>.insteadOf` settings in the environment of the built `mxv`
//! binary, so no test reaches the network.

#![cfg(test)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests make their origins with their files in one commit, and the helper also makes an empty one"
)]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};
use crate::test_ports::PortBlock;

/// Each address that git rewrites, with the folder of the origins that it
/// reaches there. The SSH users `deploy` and `me` have folders of their own.
const ADDRESSES: [(&str, &str); 12] = [
    ("ssh://git@github.com/acme/", ""),
    ("ssh://git@github.com/other/", "other/"),
    ("git@github.com:acme/", ""),
    ("ssh://github.com/acme/", ""),
    ("http://github.com/acme/", ""),
    ("https://github.com/acme/", ""),
    ("ssh://deploy@github.com/acme/", "deploy/"),
    ("deploy@github.com:acme/", "deploy/"),
    ("git+ssh://deploy@github.com/acme/", "deploy/"),
    ("ssh://deploy@github.com:2222/acme/", "deploy/"),
    ("ssh://%67it@github.com/acme/", "deploy/"),
    ("ssh://me@github.com/acme/", "me/"),
];

/// A temporary directory with bare origins, a workspace root, a state
/// directory and a block of host ports.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The host ports that `mxv up` allocates from.
    ports: PortBlock,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
            ports: PortBlock::claim(),
        };
        let config = setup.root().join("config/mxv/config.toml");
        write_text(&config, &setup.ports.config_line());
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the bare origin `origins/<name>.git`, whose one commit on
    /// `main` holds `files`, each a path and its text. A `name` of
    /// `other/<repo>` makes the origin of `github.com/other/<repo>`.
    fn origin(&self, name: &str, files: &[(&str, &str)]) {
        let root = self.root();
        let seed = root.join(format!("{name}-seed"));
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        for (path, text) in files {
            write_text(&seed.join(path), text);
            git(&seed, &["add", path]);
        }
        git(
            &seed,
            &["commit", "--quiet", "--allow-empty", "-m", "Start"],
        );
        fs::create_dir_all(root.join("origins")).unwrap();
        let bare = format!("origins/{name}.git");
        git(
            &root,
            &["clone", "--quiet", "--bare", &format!("{name}-seed"), &bare],
        );
        fs::remove_dir_all(&seed).unwrap();
    }

    /// Commits `files` to `main` of the bare origin `origins/<name>.git`,
    /// which [`Setup::origin`] made.
    fn commit(&self, name: &str, files: &[(&str, &str)]) {
        let root = self.root();
        let seed = root.join("commit-seed");
        let bare = format!("origins/{name}.git");
        git(&root, &["clone", "--quiet", &bare, "commit-seed"]);
        for (path, text) in files {
            write_text(&seed.join(path), text);
            git(&seed, &["add", path]);
        }
        git(&seed, &["commit", "--quiet", "-m", "Change"]);
        git(&seed, &["push", "--quiet", "origin", "HEAD:main"]);
        fs::remove_dir_all(&seed).unwrap();
    }

    /// Returns the command `mxv` with `args`, with base directories of its
    /// own, and with git sending each address of [`ADDRESSES`] to its folder
    /// of the directory of the origins.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        let command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("GIT_CONFIG_COUNT", ADDRESSES.len().to_string())
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"));
        let addresses = ADDRESSES.iter().enumerate();
        addresses.fold(command, |command, (index, (address, folder))| {
            let origins = root.join("origins");
            command
                .env(
                    format!("GIT_CONFIG_KEY_{index}"),
                    format!("url.file://{}/{folder}.insteadOf", origins.display()),
                )
                .env(format!("GIT_CONFIG_VALUE_{index}"), address)
        })
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code, the
    /// JSON document and standard error.
    fn json(&self, args: &[&str]) -> (i32, Value, String) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (
            output.status.code().unwrap(),
            document,
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Runs `mxv` with `args`, and returns the exit code, standard output
    /// and standard error.
    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Returns the directory of the workspace `triage`.
    fn workspace(&self) -> PathBuf {
        self.root().join("workspaces/triage")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.json(&["down", "-w", "triage"]);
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

/// Returns the manifest of an app whose process `unit` listens on the port
/// `port` and declares `needs`.
fn app(unit: &str, port: &str, needs: &str) -> String {
    format!(
        "version = 1\nports = [\"{port}\"]\n\n[processes.{unit}]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = {{ PORT = \"{port}\" }}\nlisten = \"{port}\"\nready = {{ log = \"^ready$\" }}\n\n{needs}"
    )
}

/// Returns a `[needs.<name>]` table whose provider is
/// `github.com/acme/<repo>` and whose `from` is `from`.
fn need(name: &str, repo: &str, from: &str) -> String {
    format!("[needs.{name}]\nrepo = \"github.com/acme/{repo}\"\nfrom = \"{from}\"\n\n")
}

/// Returns a starmap entry of `variable` whose bind is the URL that the
/// need `need` gives, required unless `optional`.
fn bound(variable: &str, need: &str, optional: bool) -> String {
    let unset = if optional { "optional" } else { "required" };
    format!(
        "[variables.{variable}]\npurpose = \"A value of another service.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {{ provided = \"multiverse/url\", need = \"{need}\" }}\n\n"
    )
}

/// Makes the origins of the inbox case: `inbox` requires `auth` and can
/// start without `billing`, and `auth` needs `inbox` back, which ends the
/// walk at the checkout the workspace has. `billing` has no origin, so a
/// fetch of it would fail.
fn inbox_case(setup: &Setup) {
    let inbox = app(
        "web",
        "http",
        &(need("auth", "auth", "api") + &need("billing", "billing", "api")),
    );
    let inbox_spec = bound("AUTH_URL", "auth", false) + &bound("BILLING_URL", "billing", true);
    setup.origin(
        "inbox",
        &[("mxv.toml", &inbox), ("starmap.toml", &inbox_spec)],
    );
    let auth = app("server", "api", &need("inbox", "inbox", "http"));
    setup.origin(
        "auth",
        &[
            ("mxv.toml", &auth),
            ("starmap.toml", &bound("INBOX_URL", "inbox", true)),
        ],
    );
}

/// Returns the consumer, need, state and folder of each row of `document`.
fn rows(document: &Value) -> Vec<(String, String, String, Value)> {
    document["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no rows in {document}"))
        .iter()
        .map(|row| {
            (
                row["consumer"].as_str().unwrap().to_owned(),
                row["need"].as_str().unwrap().to_owned(),
                row["state"].as_str().unwrap().to_owned(),
                row["folder"].clone(),
            )
        })
        .collect()
}

/// Returns the row of the need `need` of `consumer`, written as a tuple.
fn row(
    consumer: &str,
    need: &str,
    state: &str,
    folder: Option<&str>,
) -> (String, String, String, Value) {
    (
        consumer.to_owned(),
        need.to_owned(),
        state.to_owned(),
        folder.map_or(Value::Null, Value::from),
    )
}

#[test]
fn add_needed_dry_run_lists_the_provider_it_would_add_and_adds_nothing() {
    let setup = Setup::new();
    inbox_case(&setup);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed", "--dry-run"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "would add", Some("auth")),
            row("inbox", "billing", "optional", None),
            row("auth", "inbox", "present", Some("inbox")),
        ]
    );
    let first = &document["data"][0];
    assert_eq!(first["provider"], "github.com/acme/auth", "{document}");
    assert_eq!(first["file"], "inbox/mxv.toml", "{document}");
    assert_eq!(first["line"], 10, "{document}");
    assert!(!setup.workspace().join("auth").exists());
}

#[test]
fn add_needed_adds_each_missing_provider_and_a_rerun_finds_it_present() {
    let setup = Setup::new();
    inbox_case(&setup);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        rows(&document)[0],
        row("inbox", "auth", "added", Some("auth"))
    );
    assert!(setup.workspace().join("auth/mxv.toml").is_file());
    let (exit, text, stderr) = setup.text(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 0, "{text}{stderr}");
    assert!(
        text.lines()
            .any(|line| line.split_whitespace().collect::<Vec<_>>()
                == ["inbox", "auth", "github.com/acme/auth", "present"]),
        "{text}"
    );
}

#[test]
fn a_need_is_added_from_its_origin_when_a_directory_has_its_name() {
    let folder = "github.com/acme/auth";
    let clone = ["clone", "--quiet"];
    let submodule = ["-c", "protocol.file.allow=always", "submodule", "add"];
    for (words, inside, url) in [
        (
            &clone[..],
            false,
            "https://someone:s3cret@github.com/acme/auth",
        ),
        (&submodule, true, "ssh://deploy@github.com/acme/auth"),
    ] {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, folder, &[("git.txt", "")]);
        setup.origin("deploy/auth", &[("deploy.txt", "")]);
        let from = if inside {
            setup.workspace().join("inbox")
        } else {
            setup.root()
        };
        let theirs = setup.root().join("origins/deploy/auth.git");
        git(
            &from,
            &[words, &[theirs.to_str().unwrap(), folder]].concat(),
        );
        git(&from.join(folder), &["remote", "set-url", "origin", url]);

        let output = setup
            .command(&["add", "-w", "triage", "--needed", "--json"])
            .current_dir(&from)
            .output()
            .unwrap();

        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(0), "{url}: {printed}");
        for hidden in ["s3cret", "sign-in details", "deploy@"] {
            assert!(!printed.contains(hidden), "{url}: {printed}");
        }
        let checkout = setup.workspace().join("auth");
        assert!(checkout.join("git.txt").is_file(), "{url}");
        assert!(!checkout.join("deploy.txt").exists(), "{url}");
        let origin = auth_origin(&setup, "triage");
        assert_eq!(origin, "ssh://git@github.com/acme/auth", "{url}");
        assert_eq!(recorded(&setup), "", "{url}");
    }
}

#[test]
fn add_needed_reports_an_unreachable_provider_and_still_adds_the_others() {
    let setup = Setup::new();
    let inbox = app(
        "web",
        "http",
        &(need("auth", "auth", "api") + &need("ledger", "ledger", "api")),
    );
    setup.origin("inbox", &[("mxv.toml", &inbox)]);
    setup.origin("auth", &[]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "added", Some("auth")),
            row("inbox", "ledger", "unreachable", None),
        ]
    );
    let failure = &document["failures"][0];
    assert_eq!(failure["code"], "mxv::needs::unreachable", "{document}");
    assert_eq!(
        failure["message"],
        "mxv could not fetch \"github.com/acme/ledger\", which \"inbox\" needs for \"ledger\"",
        "{document}"
    );
    assert_eq!(
        failure["recovery"]["run"], "git ls-remote https://github.com/acme/ledger",
        "{document}"
    );
    let again = failure["alternatives"][0]["then"]["call"].as_str().unwrap();
    assert_eq!(again, "mxv add --workspace triage --needed", "{document}");
    assert!(
        stderr.contains("info: \"github.com/acme/auth\" has no mxv.toml on its default branch, so mxv follows no needs from it"),
        "{stderr}"
    );
    assert!(setup.workspace().join("auth").is_dir());
    // The printed step runs from outside the workspace once origin answers.
    setup.origin("ledger", &[]);
    let words: Vec<&str> = again.split(' ').skip(1).collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert!(setup.workspace().join("ledger").is_dir());
}

#[test]
fn a_start_that_lacks_several_repositories_adds_them_all_with_one_step() {
    let setup = Setup::new();
    let inbox = app(
        "web",
        "http",
        &(need("auth", "auth", "api") + &need("ledger", "ledger", "api")),
    );
    let spec = bound("AUTH_URL", "auth", false) + &bound("LEDGER_URL", "ledger", false);
    setup.origin("inbox", &[("mxv.toml", &inbox), ("starmap.toml", &spec)]);
    for name in ["auth", "ledger"] {
        setup.origin(name, &[("mxv.toml", &app("server", "api", ""))]);
    }
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");

    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    let step = "mxv add --workspace triage --needed";
    assert_eq!(
        document["recovery"],
        serde_json::json!({"kind": "run", "call": step}),
        "{document}"
    );
    // The printed step runs from outside the workspace, and then the start.
    let words: Vec<&str> = step.split(' ').skip(1).collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 0, "{document}{stderr}");
    for name in ["auth", "ledger"] {
        assert!(setup.workspace().join(name).is_dir(), "{name}");
    }
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
}

/// Returns a directory whose `git` kills the mxv that runs it when mxv
/// starts a clone, and runs git otherwise.
fn git_that_stops_a_clone(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = root.join("stop");
    let git = dir.join("git");
    write_text(
        &git,
        &format!(
            "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = clone ]; then\n    kill -9 $PPID\n    exit 1\n  fi\ndone\nPATH={PATH}\nexec git \"$@\"\n"
        ),
    );
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// Returns a workspace `triage` of `github.com/acme/inbox` in which
/// `mxv add --needed` stopped while it cloned `github.com/acme/auth`.
fn stopped_add_of_an_origin() -> Setup {
    let setup = Setup::new();
    let inbox = app("web", "http", &need("auth", "auth", "api"));
    setup.origin("inbox", &[("mxv.toml", &inbox)]);
    setup.origin("auth", &[]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let stop = git_that_stops_a_clone(&setup.root());
    let output = setup
        .command(&["add", "-w", "triage", "--needed"])
        .env("PATH", format!("{}:{PATH}", stop.display()))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), None, "{output:?}");
    setup
}

#[test]
fn a_stopped_add_of_an_origin_is_resumed_by_the_step_that_the_next_refusal_prints() {
    let setup = stopped_add_of_an_origin();
    let step = "mxv add --workspace triage --repo github.com/acme/auth --as auth";
    for args in [
        &["up", "-w", "triage"][..],
        &["add", "-w", "triage", "--repo", "github.com/other/docs"],
    ] {
        let (exit, document, stderr) = setup.json(args);
        assert_eq!(exit, 1, "{args:?}: {document}{stderr}");
        assert_eq!(document["code"], "mxv::checkout::incomplete", "{document}");
        assert_eq!(
            document["recovery"],
            serde_json::json!({"kind": "run", "call": step}),
            "{args:?}: {document}"
        );
    }
    // The printed step runs from outside the workspace.
    let words: Vec<&str> = step.split(' ').skip(1).collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 0, "{document}{stderr}");
    let auth = setup.workspace().join("auth");
    assert_eq!(git(&auth, &["branch", "--show-current"]).trim(), "triage");
}

#[test]
fn a_stopped_add_whose_mirror_records_another_origin_leaves_the_caller_the_repository() {
    let setup = stopped_add_of_an_origin();
    let mirror = setup
        .root()
        .join("data/mxv/mirrors/github.com/acme/auth.git");
    for origin in [
        "/srv/auth",
        "https://a:b@github.com/acme/auth",
        "https://github.com/other/auth",
    ] {
        git(&mirror, &["config", "mxv.origin", origin]);
        let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
        assert_eq!(exit, 1, "{document}{stderr}");
        assert_eq!(
            document["recovery"]["call"],
            "mxv add --workspace triage --repo <PATH|ORIGIN> --as auth",
            "{origin}: {document}"
        );
        assert!(!document.to_string().contains("a:b"), "{document}");
    }
}

#[test]
fn add_needed_refuses_two_providers_with_one_last_name_and_adds_nothing() {
    let setup = Setup::new();
    let inbox = app(
        "web",
        "http",
        &(need("auth", "auth", "api")
            + "[needs.sso]\nrepo = \"github.com/other/auth\"\nfrom = \"api\"\n\n"),
    );
    setup.origin("inbox", &[("mxv.toml", &inbox)]);
    setup.origin("auth", &[]);
    setup.origin("other/auth", &[]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let mut step = String::new();
    for run in [&["--dry-run"][..], &[]] {
        let args = [&["add", "-w", "triage", "--needed"][..], run].concat();
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 1, "{args:?}: {document}{stderr}");
        assert_eq!(document["code"], "mxv::checkout::name_taken", "{document}");
        assert_eq!(
            document["message"],
            "the checkouts of \"github.com/acme/auth\" and \"github.com/other/auth\" would both take the folder \"auth\"",
            "{document}"
        );
        // The step names the workspace, and it is a dry run after a dry run.
        step = ["mxv add --workspace triage --repo github.com/other/auth --as <FOLDER>"]
            .iter()
            .chain(run)
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            document["recovery"],
            serde_json::json!({"kind": "run", "call": step}),
            "{document}"
        );
        assert!(!setup.workspace().join("auth").exists(), "{args:?}");
    }
    // The printed step runs from outside the workspace.
    let words: Vec<&str> = step
        .split(' ')
        .skip(1)
        .map(|word| if word == "<FOLDER>" { "sso" } else { word })
        .collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "added", Some("auth")),
            row("inbox", "sso", "present", Some("sso")),
        ]
    );
}

#[test]
fn add_needed_refuses_repo_and_as() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&["add", "--needed", "--repo", "web"]);
    assert_eq!(exit, 2, "{stderr}");
    assert!(stderr.contains("--needed"), "{stderr}");
    let (exit, _, stderr) = setup.text(&["add", "--needed", "--as", "web"]);
    assert_eq!(exit, 2, "{stderr}");
}

/// Makes the inbox case and the workspace `triage` of `inbox` and `auth`,
/// with the inbox's port bind `AUTH_PORT` to the need `auth` beside its
/// URL bind, and the service `mail` of `kind` in the inbox's manifest when
/// one is given.
fn inbox_workspace(setup: &Setup, kind: Option<&str>) {
    let service = kind.map_or_else(String::new, |kind| {
        format!("[service.mail]\nkind = \"{kind}\"\n\n")
    });
    let inbox = app(
        "web",
        "http",
        &(need("auth", "auth", "api") + &need("billing", "billing", "api") + &service),
    );
    let inbox_spec = bound("AUTH_URL", "auth", false)
        + &bound("BILLING_URL", "billing", true)
        + "[variables.AUTH_PORT]\npurpose = \"The auth service's port.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"shown\"\nsource = \"provided\"\nbind = { provided = \"multiverse/port\", need = \"auth\" }\n";
    setup.origin(
        "inbox",
        &[("mxv.toml", &inbox), ("starmap.toml", &inbox_spec)],
    );
    let auth = app("server", "api", &need("inbox", "inbox", "http"));
    setup.origin(
        "auth",
        &[
            ("mxv.toml", &auth),
            ("starmap.toml", &bound("INBOX_URL", "inbox", true)),
        ],
    );
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 0, "{document}{stderr}");
}

/// Returns the row of `document` whose `key` is `value`.
fn find<'a>(document: &'a Value, key: &str, value: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no rows in {document}"))
        .iter()
        .find(|row| row[key] == value)
        .unwrap_or_else(|| panic!("no row with {key} {value} in {document}"))
}

#[test]
fn needs_w_names_the_checkout_that_meets_each_need_and_no_url_before_up() {
    let setup = Setup::new();
    inbox_workspace(&setup, None);
    let (exit, document, stderr) = setup.json(&["needs", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let met: Vec<(&str, &str, &Value)> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["consumer"].as_str().unwrap(),
                row["need"].as_str().unwrap(),
                &row["met_by"],
            )
        })
        .collect();
    assert_eq!(
        met,
        [
            ("inbox", "auth", &Value::from("auth")),
            ("inbox", "billing", &Value::Null),
            ("auth", "inbox", &Value::from("inbox")),
        ]
    );
    let auth = find(&document, "need", "auth");
    assert_eq!(auth["variables"][0]["process"], "inbox-web", "{document}");
    assert_eq!(auth["variables"][0]["name"], "AUTH_PORT", "{document}");
    assert_eq!(auth["variables"][1]["name"], "AUTH_URL", "{document}");
    assert_eq!(auth["variables"][1]["url"], Value::Null, "{document}");
}

#[test]
fn needs_w_and_status_give_each_url_after_up() {
    let setup = Setup::new();
    inbox_workspace(&setup, None);
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, status, stderr) = setup.json(&["status", "-w", "triage", "--long"]);
    assert_eq!(exit, 0, "{status}{stderr}");
    let server = find(&status, "name", "auth-server");
    assert_eq!(server["checkout"], "auth", "{status}");
    let endpoint = &server["endpoints"][0];
    assert_eq!(endpoint["name"], "auth-api", "{status}");
    let address = endpoint["address"].as_str().unwrap().to_owned();
    assert!(address.starts_with("127.0.0.1:"), "{status}");
    assert_eq!(endpoint["url"], format!("http://{address}"), "{status}");
    assert_eq!(endpoint["route"], Value::Null, "{status}");
    let (exit, document, stderr) = setup.json(&["needs", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let auth = find(&document, "need", "auth");
    assert_eq!(auth["variables"][0]["url"], Value::Null, "{document}");
    assert_eq!(
        auth["variables"][1]["url"],
        format!("http://{address}"),
        "{document}"
    );
}

#[test]
fn needs_w_says_none_in_text_for_a_need_that_nothing_meets_and_no_variable_binds() {
    let setup = Setup::new();
    let inbox = app("web", "http", &need("billing", "billing", "api"));
    setup.origin("inbox", &[("mxv.toml", &inbox)]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, text, stderr) = setup.text(&["needs", "-w", "triage"]);
    assert_eq!(exit, 0, "{text}{stderr}");
    assert_eq!(
        text,
        "CONSUMER  NEED     MET_BY  VARIABLES\n\
         inbox     billing  none    none\n"
    );
    let (exit, document, stderr) = setup.json(&["needs", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        document["data"],
        serde_json::json!([
            {"consumer": "inbox", "need": "billing", "met_by": null, "variables": []}
        ])
    );
}

#[test]
fn needs_w_refuses_repo() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&["needs", "-w", "triage", "--repo", "inbox"]);
    assert_eq!(exit, 2, "{stderr}");
}

#[test]
fn status_long_names_each_units_checkout_and_the_smtp_inbox_page() {
    let setup = Setup::new();
    inbox_workspace(&setup, Some("smtp"));
    let (exit, status, stderr) = setup.json(&["status", "-w", "triage", "--long"]);
    assert_eq!(exit, 0, "{status}{stderr}");
    assert_eq!(
        find(&status, "name", "inbox-web")["checkout"],
        "inbox",
        "{status}"
    );
    let smtp = find(&status, "name", "mxv-smtp");
    assert_eq!(smtp["checkout"], Value::Null, "{status}");
    let names: Vec<&str> = smtp["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|endpoint| endpoint["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mxv-smtp", "inbox"], "{status}");
    let inbox = &smtp["endpoints"][1];
    match inbox["address"].as_str() {
        Some(address) => assert_eq!(inbox["url"], format!("http://{address}"), "{status}"),
        None => assert_eq!(inbox["url"], Value::Null, "{status}"),
    }
}

#[test]
fn status_long_gives_the_ses_outbox_of_mxv_aws() {
    let setup = Setup::new();
    inbox_workspace(&setup, Some("ses"));
    let (exit, status, stderr) = setup.json(&["status", "-w", "triage", "--long"]);
    assert_eq!(exit, 0, "{status}{stderr}");
    let aws = find(&status, "name", "mxv-aws");
    let outbox = aws["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|endpoint| endpoint["name"] == "outbox")
        .unwrap_or_else(|| panic!("no outbox in {status}"));
    match outbox["address"].as_str() {
        Some(address) => assert_eq!(
            outbox["url"],
            format!("http://{address}/_aws/ses"),
            "{status}"
        ),
        None => assert_eq!(outbox["url"], Value::Null, "{status}"),
    }
}

#[test]
fn status_without_long_prints_the_columns_it_printed_before() {
    let setup = Setup::new();
    inbox_workspace(&setup, None);
    let (exit, status, stderr) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}{stderr}");
    let row = find(&status, "name", "inbox-web");
    assert!(row.get("checkout").is_none(), "{status}");
    assert!(row.get("endpoints").is_none(), "{status}");
}

/// Creates the workspace `triage` of `inbox`, which needs `auth` and `docs`,
/// with a line of the person inside the text that mxv wrote in `AGENTS.md`,
/// and returns the path and the text of that file.
fn inbox_with_an_edited_agents_file(setup: &Setup) -> (PathBuf, String) {
    let needs = need("auth", "auth", "api") + &need("docs", "docs", "api");
    // mxv ignores this table of phase's and warns about it.
    let inbox = app("web", "http", &needs) + "[process.old]\nargv = [\"true\"]\n";
    setup.origin("inbox", &[("mxv.toml", &inbox)]);
    setup.origin("auth", &[]);
    setup.origin("docs", &[]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let agents = setup.workspace().join("AGENTS.md");
    let text = read_text(&agents);
    let mine = text.replacen("## Commands\n", "MY LINE\n\n## Commands\n", 1);
    assert_ne!(mine, text);
    write_text(&agents, &mine);
    (agents, mine)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test reads a file that mxv wrote"
)]
fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// Returns the warning that `agents` does not list the checkout `folder`.
fn not_listed(agents: &Path, folder: &str) -> String {
    format!(
        "mxv did not find the text that it wrote in \"{}\", so it left that file as it is, and the file does not list the new checkout \"{folder}\"",
        agents.display()
    )
}

/// Returns how many lines of `stderr` are the warning `text`.
fn warned(stderr: &str, text: &str) -> usize {
    let line = format!("warning: {text}.");
    stderr.lines().filter(|found| *found == line).count()
}

#[test]
fn add_needed_warns_of_each_checkout_that_an_edited_agents_file_does_not_list() {
    for json in [false, true] {
        let setup = Setup::new();
        let (agents, mine) = inbox_with_an_edited_agents_file(&setup);
        let args = ["add", "-w", "triage", "--needed"];
        let printed = if json {
            let (exit, document, stderr) = setup.json(&args);
            assert_eq!(exit, 0, "{document}{stderr}");
            let rows = document["data"].as_array().unwrap();
            assert_eq!(rows.len(), 2, "{document}");
            for (index, folder) in ["auth", "docs"].into_iter().enumerate() {
                assert_eq!(rows[index]["state"], "added", "{document}");
                let warnings = rows[index]["warnings"].as_str().unwrap_or_default();
                assert!(
                    warnings.ends_with(&not_listed(&agents, folder)),
                    "{document}"
                );
                // The warning about the manifest of `inbox` comes once.
                assert_eq!(warnings.contains("[process."), index == 0, "{document}");
            }
            format!("{document}{stderr}")
        } else {
            let (exit, stdout, stderr) = setup.text(&args);
            assert_eq!(exit, 0, "{stdout}{stderr}");
            for folder in ["auth", "docs"] {
                let warning = not_listed(&agents, folder);
                assert_eq!(warned(&stderr, &warning), 1, "{stdout}{stderr}");
            }
            assert_eq!(stderr.matches("warning: ").count(), 3, "{stderr}");
            format!("{stdout}{stderr}")
        };
        assert!(!printed.contains("MY LINE"), "{printed}");
        assert_eq!(read_text(&agents), mine);
        assert!(setup.workspace().join("docs/.git").is_dir());
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 0, "{document}{stderr}");
        for row in document["data"].as_array().unwrap() {
            assert!(row["warnings"].is_null(), "{document}");
        }
    }
}

#[test]
fn add_needed_that_stops_at_a_later_provider_still_warns_of_the_ones_before_it() {
    let setup = Setup::new();
    let (agents, mine) = inbox_with_an_edited_agents_file(&setup);
    setup.commit("docs", &[("mxv.toml", &unmergeable())]);
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert!(setup.workspace().join("auth/.git").is_dir());
    let warning = not_listed(&agents, "auth");
    assert_eq!(warned(&stderr, &warning), 1, "{document}{stderr}");
    let warnings = document["data"][0]["warnings"].as_str().unwrap_or_default();
    assert!(warnings.ends_with(&warning), "{document}");
    assert_eq!(read_text(&agents), mine);
}

/// Returns a manifest that parses alone and that no workspace of several
/// checkouts can merge, because its port has a name of 64 letters, the most
/// that a name holds, and the merge puts the checkout's folder before it.
fn unmergeable() -> String {
    app("server", &"p".repeat(64), "")
}

/// Makes the origin of `inbox`, which needs `github.com/acme/<repo>` for
/// each `(need, repo)` of `needs`, and the workspace `triage` of `inbox`.
fn inbox_needing(setup: &Setup, needs: &[(&str, &str)]) {
    let needs: String = needs
        .iter()
        .map(|(name, repo)| need(name, repo, "api"))
        .collect();
    setup.origin("inbox", &[("mxv.toml", &app("web", "http", &needs))]);
    let (exit, document, stderr) =
        setup.json(&["new", "triage", "--repo", "github.com/acme/inbox"]);
    assert_eq!(exit, 0, "{document}{stderr}");
}

/// Makes a workspace whose `inbox` needs `docs`, which mxv can add, and then
/// `github.com/acme/<repo>`, which it cannot, and lets `prepare` change the
/// workspace's directory. Checks that the dry run and the run of
/// `mxv add --needed` both refuse with `code` before they add `docs`, and
/// returns the refusal of the run.
fn refused_before_any_add(repo: &str, code: &str, prepare: impl Fn(&Path)) -> (Setup, Value) {
    let setup = Setup::new();
    inbox_needing(&setup, &[("a-docs", "docs"), ("b-other", repo)]);
    setup.origin("docs", &[]);
    setup.origin(repo, &[]);
    prepare(&setup.workspace());
    let before = entries(&setup.workspace());
    let mut refusal = Value::Null;
    for last in [&["--dry-run"][..], &[]] {
        let args = [&["add", "-w", "triage", "--needed"][..], last].concat();
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 1, "{args:?}: {document}{stderr}");
        assert_eq!(document["code"], code, "{args:?}: {document}");
        assert_eq!(entries(&setup.workspace()), before, "{args:?}");
        refusal = document;
    }
    (setup, refusal)
}

/// Returns the names in the directory `dir`, sorted.
#[expect(
    clippy::disallowed_methods,
    reason = "the test lists a directory that mxv must leave as it is"
)]
fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const NAME_TAKEN: &str = "mxv::checkout::name_taken";
const INVALID_NAME: &str = "mxv::checkout::invalid_name";

/// How each refusal of a provider's folder ends.
const FOUND_BY_ORIGIN: &str =
    "; once it is added under another folder, mxv finds that checkout by its origin";

#[test]
fn needed_dry_run_refuses_a_provider_whose_folder_exists_in_the_workspace_directory() {
    let (_setup, refusal) = refused_before_any_add("auth", NAME_TAKEN, |workspace| {
        fs::create_dir(workspace.join("auth")).unwrap();
    });
    assert_eq!(
        refusal["message"],
        format!(
            "the provider \"github.com/acme/auth\" would take the folder \"auth\", which a file or directory in the workspace's directory already has{FOUND_BY_ORIGIN}"
        ),
        "{refusal}"
    );
}

#[test]
fn needed_refuses_a_provider_whose_folder_is_a_name_mxv_writes_before_adding_any() {
    let (_setup, refusal) = refused_before_any_add("mxv.toml", INVALID_NAME, |_| {});
    let message = refusal["message"].as_str().unwrap();
    assert!(
        message.starts_with("\"mxv.toml\" is not a folder name: ")
            && message.contains("a file that mxv writes")
            && message.ends_with(FOUND_BY_ORIGIN),
        "{refusal}"
    );
}

#[test]
fn needed_refuses_a_provider_whose_name_is_no_folder_name_before_adding_any() {
    let (_setup, refusal) = refused_before_any_add("Auth", INVALID_NAME, |_| {});
    let message = refusal["message"].as_str().unwrap();
    assert!(
        message.starts_with("\"Auth\" is not a folder name: "),
        "{refusal}"
    );
    assert_eq!(
        refusal["recovery"]["call"],
        "mxv add --workspace triage --repo github.com/acme/Auth --as <FOLDER>",
        "{refusal}"
    );
}

#[test]
fn add_and_needed_refuse_the_same_folders() {
    type Prepare = fn(&Setup);
    let cases: [(&str, &str, Prepare); 6] = [
        ("auth", NAME_TAKEN, |setup| {
            fs::create_dir(setup.workspace().join("auth")).unwrap();
        }),
        ("auth", NAME_TAKEN, |setup| {
            write_text(&setup.workspace().join("auth"), "mine\n");
        }),
        // A link that leads nowhere still takes the name.
        ("auth", NAME_TAKEN, |setup| {
            std::os::unix::fs::symlink("nowhere", setup.workspace().join("auth")).unwrap();
        }),
        ("auth", NAME_TAKEN, |setup| {
            setup.origin("other/auth", &[]);
            let args = ["add", "-w", "triage", "--repo", "github.com/other/auth"];
            let (exit, document, stderr) = setup.json(&args);
            assert_eq!(exit, 0, "{document}{stderr}");
        }),
        ("mxv.toml", INVALID_NAME, |_| {}),
        ("Auth", INVALID_NAME, |_| {}),
    ];
    for (index, (repo, code, prepare)) in cases.into_iter().enumerate() {
        let setup = Setup::new();
        inbox_needing(&setup, &[("auth", repo)]);
        setup.origin(repo, &[]);
        prepare(&setup);
        let origin = format!("github.com/acme/{repo}");
        for what in [&["--needed"][..], &["--repo", &origin]] {
            for last in [&["--dry-run"][..], &[]] {
                let args = [&["add", "-w", "triage"][..], what, last].concat();
                let (exit, document, stderr) = setup.json(&args);
                assert_eq!(exit, 1, "case {index}, {args:?}: {document}{stderr}");
                assert_eq!(document["code"], code, "case {index}, {args:?}: {document}");
            }
        }
    }
}

#[test]
fn needed_hint_for_a_taken_folder_names_mxv_add_with_as() {
    let setup = Setup::new();
    inbox_needing(&setup, &[("auth", "auth")]);
    setup.origin("auth", &[]);
    setup.origin("other/auth", &[]);
    let other = ["add", "-w", "triage", "--repo", "github.com/other/auth"];
    let (exit, document, stderr) = setup.json(&other);
    assert_eq!(exit, 0, "{document}{stderr}");
    let needed = ["add", "-w", "triage", "--needed"];
    let (exit, document, stderr) = setup.json(&needed);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(document["code"], NAME_TAKEN, "{document}");
    assert_eq!(
        document["message"],
        format!(
            "the checkout of \"github.com/acme/auth\" would take the folder \"auth\", which another checkout of the workspace or a file that mxv writes already has{FOUND_BY_ORIGIN}"
        ),
        "{document}"
    );
    let step = "mxv add --workspace triage --repo github.com/acme/auth --as <FOLDER>";
    assert_eq!(
        document["recovery"],
        serde_json::json!({"kind": "run", "call": step}),
        "{document}"
    );
    // The printed step runs from outside the workspace, and the walk then
    // finds the provider in the folder that the person chose.
    let words: Vec<&str> = step
        .split(' ')
        .skip(1)
        .map(|word| if word == "<FOLDER>" { "sign-in" } else { word })
        .collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (exit, document, stderr) = setup.json(&needed);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [row("inbox", "auth", "present", Some("sign-in"))]
    );
}

/// The reason of each row whose provider the run did not reach, because the
/// add of `github.com/acme/billing` failed before it.
const STOPPED: &str =
    "mxv stopped before adding it, because the add of \"github.com/acme/billing\" failed";

/// Makes the workspace `triage` of an `inbox` that needs `auth`, `billing`
/// and `docs`, of which `billing` has the manifest `billing`.
fn three_providers(setup: &Setup, billing: &str) {
    inbox_needing(
        setup,
        &[("auth", "auth"), ("billing", "billing"), ("docs", "docs")],
    );
    setup.origin("auth", &[]);
    setup.origin("billing", &[("mxv.toml", billing)]);
    setup.origin("docs", &[]);
}

#[test]
fn needed_prints_the_rows_of_providers_it_added_when_a_later_add_fails() {
    let setup = Setup::new();
    three_providers(&setup, &unmergeable());
    let needed = ["add", "-w", "triage", "--needed"];
    let (exit, document, stderr) = setup.json(&needed);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "added", Some("auth")),
            row("inbox", "billing", "not added", None),
            row("inbox", "docs", "not added", None),
        ]
    );
    // The failure in the same document says why `billing` is not added.
    assert_eq!(document["data"][1]["reason"], Value::Null, "{document}");
    assert_eq!(document["data"][2]["reason"], STOPPED, "{document}");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    assert_eq!(failures[0]["key"], "inbox/billing", "{document}");
    assert_eq!(failures[0]["code"], "mxv::manifest::invalid", "{document}");
    assert!(setup.workspace().join("auth/.git").is_dir());
    assert!(!setup.workspace().join("billing").exists());
    assert!(!setup.workspace().join("docs").exists());

    setup.commit("billing", &[("mxv.toml", &app("server", "api", ""))]);
    let (exit, document, stderr) = setup.json(&needed);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "present", Some("auth")),
            row("inbox", "billing", "added", Some("billing")),
            row("inbox", "docs", "added", Some("docs")),
        ]
    );
}

#[test]
fn needed_prints_a_provider_it_could_not_fetch_beside_a_later_add_that_fails() {
    let setup = Setup::new();
    inbox_needing(
        &setup,
        &[
            ("auth", "auth"),
            ("billing", "billing"),
            ("ledger", "ledger"),
        ],
    );
    setup.origin("auth", &[]);
    setup.origin("billing", &[("mxv.toml", &unmergeable())]);
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    let failures: Vec<(&str, &str)> = document["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            (
                failure["key"].as_str().unwrap(),
                failure["code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        failures,
        [
            ("inbox/ledger", "mxv::needs::unreachable"),
            ("inbox/billing", "mxv::manifest::invalid"),
        ],
        "{document}"
    );
}

/// An invented secret that stands where a value of a provider's `mxv.toml`
/// belongs.
const SENTINEL: &str = "Sk-Live-9f8E7d6C5b4A";

/// Returns a manifest that mxv refuses, because its `version` is a text that
/// holds [`SENTINEL`], with `needs` after it.
fn unparsed(needs: &str) -> String {
    format!("version = \"{SENTINEL}\"\n\n{needs}")
}

/// The start of the line that says that the `mxv.toml` of
/// `github.com/acme/billing` does not parse.
const UNPARSED: &str = "info: \"github.com/acme/billing\" has an mxv.toml on its default branch that does not parse, so mxv follows each of its needs as required: \"mxv.toml\":1: ";

#[test]
fn needed_says_when_a_providers_mxv_toml_does_not_parse_and_follows_every_need() {
    let setup = Setup::new();
    three_providers(&setup, &unparsed(&need("ledger", "ledger", "api")));
    // The starmap file makes the need optional, and mxv cannot read which
    // starmap files a manifest names when the manifest does not parse.
    setup.commit(
        "billing",
        &[("starmap.toml", &bound("LEDGER_URL", "ledger", true))],
    );
    setup.origin("ledger", &[]);
    let args = ["add", "-w", "triage", "--needed", "--dry-run"];
    let (exit, document, stderr) = setup.json(&args);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert!(
        rows(&document).contains(&row("billing", "ledger", "would add", Some("ledger"))),
        "{document}"
    );
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("does not parse"))
        .collect();
    let [line] = lines[..] else {
        panic!("{stderr}");
    };
    assert!(line.starts_with(UNPARSED), "{stderr}");
    assert!(line.len() > UNPARSED.len(), "{stderr}");
    let (_, stdout, stderr) = setup.text(&args);
    assert!(stderr.contains(UNPARSED), "{stderr}");
    for printed in [document.to_string(), line.to_owned(), stdout, stderr] {
        assert!(!printed.contains(SENTINEL), "{printed}");
    }
}

/// mxv refuses nothing before the first add for a provider whose `mxv.toml`
/// does not parse. The add of that provider fails, because the workspace
/// merges the manifests of its checkouts, and the providers before it stay.
#[test]
fn needed_stops_at_a_provider_whose_mxv_toml_does_not_parse_and_keeps_the_ones_before_it() {
    let setup = Setup::new();
    three_providers(&setup, &unparsed(""));
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert!(stderr.contains(UNPARSED), "{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "added", Some("auth")),
            row("inbox", "billing", "not added", None),
            row("inbox", "docs", "not added", None),
        ]
    );
    assert_eq!(
        document["failures"][0]["code"], "mxv::manifest::invalid",
        "{document}"
    );
    assert!(setup.workspace().join("auth/.git").is_dir());
    assert!(!setup.workspace().join("billing").exists());
    for printed in [document.to_string(), stderr] {
        assert!(!printed.contains(SENTINEL), "{printed}");
    }
}

#[test]
fn needed_prints_every_row_as_not_added_when_the_first_add_fails() {
    let setup = Setup::new();
    inbox_needing(&setup, &[("billing", "billing"), ("docs", "docs")]);
    setup.origin("billing", &[("mxv.toml", &unmergeable())]);
    setup.origin("docs", &[]);
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "billing", "not added", None),
            row("inbox", "docs", "not added", None),
        ]
    );
    assert_eq!(
        document["failures"][0]["code"], "mxv::manifest::invalid",
        "{document}"
    );
    assert!(!setup.workspace().join("billing").exists());
    assert!(!setup.workspace().join("docs").exists());
}

#[test]
fn needed_gives_one_failure_for_a_provider_that_two_consumers_need() {
    let setup = Setup::new();
    inbox_needing(&setup, &[("auth", "auth"), ("billing", "billing")]);
    let auth = app("server", "api", &need("ledger", "billing", "api"));
    setup.origin("auth", &[("mxv.toml", &auth)]);
    setup.origin("billing", &[("mxv.toml", &unmergeable())]);
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        rows(&document),
        [
            row("inbox", "auth", "added", Some("auth")),
            row("inbox", "billing", "not added", None),
            row("auth", "ledger", "not added", None),
        ]
    );
    for index in [1, 2] {
        assert_eq!(document["data"][index]["reason"], Value::Null, "{document}");
    }
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    assert_eq!(failures[0]["key"], "inbox/billing", "{document}");
    assert_eq!(failures[0]["code"], "mxv::manifest::invalid", "{document}");
}

/// Makes the workspace `triage` as mxv made workspaces before clones: its
/// checkout `inbox`, which holds `files`, is a git worktree of a clone of the
/// person, and its record has version 1 and no `kind`.
fn worktree_of_inbox(setup: &Setup, files: &[(&str, &str)]) {
    let root = setup.root();
    let checkout = setup.workspace().join("inbox");
    let source = root.join("person/inbox");
    setup.origin("inbox", files);
    fs::create_dir_all(root.join("person")).unwrap();
    fs::create_dir_all(setup.workspace()).unwrap();
    git(
        &root,
        &["clone", "--quiet", "origins/inbox.git", "person/inbox"],
    );
    let path = checkout.to_str().unwrap();
    git(
        &source,
        &["worktree", "add", "--quiet", "-b", "triage", path],
    );
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    let record = serde_json::json!({
        "version": 1,
        "name": "triage",
        "path": setup.workspace(),
        "checkouts": [{
            "name": "inbox",
            "backend": "git",
            "source": source,
            "path": checkout,
            "branch": "triage",
            "base": "refs/remotes/origin/main",
            "commit": commit.trim(),
        }],
    });
    write_text(
        &root.join("state/mxv/workspaces/triage.json"),
        &record.to_string(),
    );
}

#[test]
fn needed_refuses_to_add_to_a_workspace_of_worktrees_before_it_checks_a_folder() {
    // A free folder, a taken one and a name that is no folder name.
    for (repo, taken) in [("auth", false), ("auth", true), ("Auth", false)] {
        let setup = Setup::new();
        let inbox = app("web", "http", &need("auth", repo, "api"));
        worktree_of_inbox(&setup, &[("mxv.toml", &inbox)]);
        setup.origin(repo, &[]);
        if taken {
            fs::create_dir(setup.workspace().join(repo)).unwrap();
        }
        let before = entries(&setup.workspace());
        let origin = format!("github.com/acme/{repo}");
        for last in [&["--dry-run"][..], &[]] {
            let refused = |what: &[&str]| {
                let args = [&["add", "-w", "triage"][..], what, last].concat();
                let (exit, document, stderr) = setup.json(&args);
                assert_eq!(exit, 1, "{args:?}: {document}{stderr}");
                ["code", "message", "recovery", "fields"].map(|key| document[key].clone())
            };
            let needed = refused(&["--needed"]);
            assert_eq!(needed[0], "mxv::workspace::worktree_kind", "{needed:?}");
            assert_eq!(needed, refused(&["--repo", &origin]));
        }
        assert_eq!(entries(&setup.workspace()), before);
    }
}

#[test]
fn needed_lists_the_needs_of_a_workspace_of_worktrees_that_lacks_no_provider() {
    let setup = Setup::new();
    let inbox = app("web", "http", &need("billing", "billing", "api"));
    let spec = bound("BILLING_URL", "billing", true);
    worktree_of_inbox(&setup, &[("mxv.toml", &inbox), ("starmap.toml", &spec)]);
    for last in [&["--dry-run"][..], &[]] {
        let args = [&["add", "-w", "triage", "--needed"][..], last].concat();
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 0, "{args:?}: {document}{stderr}");
        assert_eq!(rows(&document), [row("inbox", "billing", "optional", None)]);
    }
}

/// The address of `github.com/acme/auth` that the person gives as `--repo`,
/// which differs from the one that a short form gets by itself.
const CHOSEN: &str = "ssh://git@github.com/acme/auth.git";

/// Addresses of `github.com/acme/auth` with another scheme and with another
/// SSH user.
const SPELLED: [&str; 2] = [
    "http://github.com/acme/auth",
    "ssh://deploy@github.com/acme/auth",
];

/// Runs `mxv` with `args`, which must succeed.
fn done(setup: &Setup, args: &[&str]) {
    let (exit, document, stderr) = setup.json(args);
    assert_eq!(exit, 0, "{args:?}: {document}{stderr}");
}

/// Makes the origin of `auth` with `files`, and the workspace `triage` of an
/// `inbox` whose need of `auth` spells its repository as `provider`.
fn inbox_whose_need_spells(setup: &Setup, provider: &str, files: &[(&str, &str)]) {
    let needs = format!("[needs.auth]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n");
    setup.origin("inbox", &[("mxv.toml", &app("web", "http", &needs))]);
    setup.origin("auth", files);
    done(setup, &["new", "triage", "--repo", "github.com/acme/inbox"]);
}

/// Returns the address that the mirror of `github.com/acme/auth` records, or
/// an empty text when it records none.
fn recorded(setup: &Setup) -> String {
    recorded_of(setup, "auth.git")
}

/// Returns the address that the mirror `github.com/acme/<mirror>` records, or
/// an empty text when it records none.
fn recorded_of(setup: &Setup, mirror: &str) -> String {
    let mirrors = setup.root().join("data/mxv/mirrors/github.com/acme");
    let mirror = mirrors.join(mirror);
    let args = ["config", "--default", "", "--get", "mxv.origin"];
    git(&mirror, &args).trim().to_owned()
}

/// Returns the origin of the checkout `auth` of the workspace `name`.
fn auth_origin(setup: &Setup, name: &str) -> String {
    let checkout = setup.root().join("workspaces").join(name).join("auth");
    git(&checkout, &["config", "--local", "remote.origin.url"])
        .trim()
        .to_owned()
}

/// Makes the workspace `name` of `repo`, an origin of `auth`, and returns the
/// origin of its checkout.
fn new_auth(setup: &Setup, name: &str, repo: &str) -> String {
    done(setup, &["new", name, "--repo", repo, "--no-sweep"]);
    auth_origin(setup, name)
}

#[test]
fn a_need_is_fetched_from_the_address_that_the_person_gave_and_leaves_it_recorded() {
    for provider in SPELLED {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, provider, &[]);
        assert_eq!(new_auth(&setup, "first", CHOSEN), CHOSEN);

        done(&setup, &["add", "-w", "triage", "--needed", "--dry-run"]);
        assert_eq!(recorded(&setup), CHOSEN, "{provider}");
        let later = new_auth(&setup, "second", "github.com/acme/auth");
        assert_eq!(later, CHOSEN, "{provider}");

        done(&setup, &["add", "-w", "triage", "--needed"]);
        assert_eq!(auth_origin(&setup, "triage"), CHOSEN, "{provider}");
        assert_eq!(recorded(&setup), CHOSEN, "{provider}");
        let later = new_auth(&setup, "third", "github.com/acme/auth");
        assert_eq!(later, CHOSEN, "{provider}");
    }
}

#[test]
fn a_need_whose_mirror_records_no_address_is_fetched_as_spelled_and_records_none() {
    let short = "ssh://git@github.com/acme/auth";
    for (provider, origin) in [
        ("github.com/acme/auth", short),
        (short, short),
        ("git@github.com:acme/auth", "git@github.com:acme/auth"),
        ("ssh://github.com/acme/auth", "ssh://github.com/acme/auth"),
        ("http://github.com/acme/auth", "http://github.com/acme/auth"),
        (
            "https://GitHub.com/acme/auth",
            "https://github.com/acme/auth",
        ),
    ] {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, provider, &[]);

        done(&setup, &["add", "-w", "triage", "--needed", "--dry-run"]);
        assert_eq!(recorded(&setup), "", "{provider}");

        done(&setup, &["add", "-w", "triage", "--needed"]);
        assert_eq!(auth_origin(&setup, "triage"), origin);
        assert_eq!(recorded(&setup), "", "{provider}");

        let named = new_auth(&setup, "first", "github.com/acme/auth");
        assert_eq!(named, short, "{provider}");
        assert_eq!(new_auth(&setup, "second", CHOSEN), CHOSEN);
        assert_eq!(recorded(&setup), CHOSEN, "{provider}");
    }
}

/// Spellings of `github.com/acme/auth` that name an SSH user other than
/// `git`. The last one encodes a letter of `git`.
const OTHER_USERS: [&str; 4] = [
    "ssh://deploy@github.com/acme/auth",
    "deploy@github.com:acme/auth",
    "git+ssh://deploy@github.com/acme/auth",
    "ssh://%67it@github.com/acme/auth",
];

/// The address of `github.com/acme/auth` of a person whose SSH user is not
/// `git`.
const MINE: &str = "ssh://me@github.com/acme/auth";

/// The step that gives mxv the person's own address of a repository.
const OWN_ADDRESS: &str = "mxv add --workspace triage --repo <PATH|ORIGIN>";

/// Asserts that `failure`, of `document`, says that mxv has no address of the
/// person's for the provider, and that its one step asks for it.
fn assert_asks_for_the_address(failure: &Value, document: &Value) {
    assert_eq!(failure["code"], "mxv::needs::unreachable", "{document}");
    assert_eq!(
        failure["recovery"],
        serde_json::json!({
            "kind": "after",
            "repair": "add it once with the URL that you use for it, and mxv remembers that address",
            "then": {"kind": "run", "call": OWN_ADDRESS},
        }),
        "{document}"
    );
    assert!(failure["alternatives"].is_null(), "{document}");
}

/// Why a need that names an SSH user other than `git` is not fetched.
const NO_ADDRESS: &str = "the need names an SSH user other than `git`, mxv has no address of yours for this repository, and it takes that user only from you";

#[test]
fn a_need_that_names_another_ssh_user_waits_for_the_persons_address() {
    for provider in OTHER_USERS {
        let setup = Setup::new();
        let needs = format!("[needs.auth]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n")
            + &need("ledger", "ledger", "api");
        setup.origin("inbox", &[("mxv.toml", &app("web", "http", &needs))]);
        for name in ["auth", "deploy/auth", "ledger"] {
            setup.origin(name, &[]);
        }
        done(
            &setup,
            &["new", "triage", "--repo", "github.com/acme/inbox"],
        );
        for (last, state) in [(&["--dry-run"][..], "would add"), (&[], "added")] {
            let args = [&["add", "-w", "triage", "--needed"][..], last].concat();
            let (exit, document, stderr) = setup.json(&args);
            assert_eq!(exit, 1, "{provider}: {document}{stderr}");
            assert_eq!(
                rows(&document),
                [
                    row("inbox", "auth", "unreachable", None),
                    row("inbox", "ledger", state, Some("ledger")),
                ],
                "{provider}"
            );
            let auth = &document["data"][0];
            // A `git+ssh` URL has no origin key, so it prints as a URL.
            let printed = if provider.starts_with("git+ssh:") {
                "git+ssh://github.com/acme/auth"
            } else {
                "github.com/acme/auth"
            };
            assert_eq!(auth["provider"], printed, "{document}");
            assert_eq!(auth["reason"], NO_ADDRESS, "{document}");
            let failures = document["failures"].as_array().unwrap();
            assert_eq!(failures.len(), 1, "{document}");
            assert_asks_for_the_address(&failures[0], &document);
            let message = format!(
                "mxv did not fetch \"{printed}\", which \"inbox\" needs for \"auth\": {NO_ADDRESS}"
            );
            assert_eq!(failures[0]["message"], message, "{document}");

            let (exit, text, told) = setup.text(&args);
            assert_eq!(exit, 1, "{provider}: {text}{told}");
            assert!(told.contains(NO_ADDRESS), "{provider}: {text}{told}");
            let printed = format!("{document}{stderr}{text}{told}");
            assert!(printed.contains(OWN_ADDRESS), "{printed}");
            for user in ["deploy@", "%67it"] {
                assert!(!printed.contains(user), "{provider}: {printed}");
            }
            assert!(!setup.workspace().join("auth").exists(), "{provider}");
            let mirrors = setup.root().join("data/mxv/mirrors/github.com/acme");
            for left in ["auth.git", "auth.git.lock"] {
                assert!(!mirrors.join(left).exists(), "{provider}: {left}");
            }
        }
        assert!(setup.workspace().join("ledger").is_dir(), "{provider}");
    }
}

#[test]
fn a_need_that_names_another_ssh_user_is_fetched_from_the_persons_address() {
    for provider in OTHER_USERS {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, provider, &[]);
        setup.origin("deploy/auth", &[("deploy.txt", "")]);
        setup.origin("me/auth", &[("me.txt", "")]);
        assert_eq!(new_auth(&setup, "first", MINE), MINE);

        done(&setup, &["add", "-w", "triage", "--needed", "--dry-run"]);
        done(&setup, &["add", "-w", "triage", "--needed"]);

        assert_eq!(auth_origin(&setup, "triage"), MINE, "{provider}");
        assert!(setup.workspace().join("auth/me.txt").is_file());
        assert_eq!(recorded(&setup), MINE, "{provider}");
    }
}

#[test]
fn the_step_of_a_need_that_names_another_ssh_user_records_the_address_that_it_is_given() {
    for last in [&["--dry-run"][..], &[]] {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, OTHER_USERS[0], &[]);
        setup.origin("deploy/auth", &[]);
        setup.origin("me/auth", &[]);
        let args = [&["add", "-w", "triage", "--needed"][..], last].concat();
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 1, "{document}{stderr}");
        assert_asks_for_the_address(&document["failures"][0], &document);

        let step = OWN_ADDRESS.replace("<PATH|ORIGIN>", MINE);
        let words: Vec<&str> = step.split(' ').skip(1).collect();
        done(&setup, &words);

        assert_eq!(auth_origin(&setup, "triage"), MINE);
        assert_eq!(recorded(&setup), MINE);
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 0, "{document}{stderr}");
        assert_eq!(
            rows(&document),
            [row("inbox", "auth", "present", Some("auth"))]
        );
    }
}

#[test]
fn a_need_that_names_another_ssh_user_is_not_printed_with_it_when_it_has_no_origin_key() {
    let setup = Setup::new();
    let provider = "ssh://deploy@github.com:2222/acme/x%20y/auth";
    inbox_whose_need_spells(&setup, provider, &[]);
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        document["data"][0]["provider"], "ssh://github.com:2222/acme/x%20y/auth",
        "{document}"
    );
    assert_asks_for_the_address(&document["failures"][0], &document);
    let printed = format!("{document}{stderr}");
    assert!(!printed.contains("deploy@"), "{printed}");
}

#[test]
fn a_workspace_that_has_the_provider_of_another_ssh_user_starts_as_before() {
    for provider in OTHER_USERS {
        let setup = Setup::new();
        let needs = format!("[needs.auth]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n");
        let inbox = app("web", "http", &needs);
        let spec = bound("AUTH_URL", "auth", false);
        setup.origin("inbox", &[("mxv.toml", &inbox), ("starmap.toml", &spec)]);
        setup.origin("auth", &[("mxv.toml", &app("server", "api", ""))]);
        done(
            &setup,
            &["new", "triage", "--repo", "github.com/acme/inbox"],
        );

        let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
        assert_eq!(exit, 1, "{document}{stderr}");
        let code = "mxv::manifest::provided_unknown";
        assert_eq!(document["code"], code, "{document}");
        assert_eq!(
            document["recovery"],
            serde_json::json!({"kind": "run", "call": "mxv add --workspace triage --needed"}),
            "{document}"
        );
        assert!(!document.to_string().contains("--repo"), "{document}");
        let bind = &document["fields"]["binds"][0];
        assert!(bind["repo"].is_string(), "{document}");
        let (exit, text, told) = setup.text(&["up", "-w", "triage"]);
        assert_eq!(exit, 1, "{text}{told}");
        assert_names_no_other_user(&format!("{document}{stderr}{text}{told}"));

        let auth = "github.com/acme/auth";
        done(&setup, &["add", "-w", "triage", "--repo", auth]);
        done(&setup, &["up", "-w", "triage"]);
        let (exit, document, stderr) = setup.json(&["needs", "-w", "triage"]);
        assert_eq!(exit, 0, "{document}{stderr}");
        assert_eq!(
            find(&document, "need", "auth")["met_by"],
            "auth",
            "{document}"
        );
    }
}

/// Asserts that `printed` holds no SSH user of [`OTHER_USERS`].
fn assert_names_no_other_user(printed: &str) {
    for user in ["deploy@", "%67it"] {
        assert!(!printed.contains(user), "{printed}");
    }
}

#[test]
fn a_start_that_leaves_an_optional_need_of_another_ssh_user_unset_names_no_user() {
    for provider in OTHER_USERS {
        let setup = Setup::new();
        let needs = format!("[needs.auth]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n");
        let inbox = app("web", "http", &needs);
        let spec = bound("AUTH_URL", "auth", true);
        setup.origin("inbox", &[("mxv.toml", &inbox), ("starmap.toml", &spec)]);
        done(
            &setup,
            &["new", "triage", "--repo", "github.com/acme/inbox"],
        );
        let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
        assert_eq!(exit, 0, "{document}{stderr}");
        done(&setup, &["down", "-w", "triage"]);
        let (exit, text, told) = setup.text(&["up", "-w", "triage"]);
        assert_eq!(exit, 0, "{text}{told}");
        for printed in [format!("{document}{stderr}"), format!("{text}{told}")] {
            assert!(printed.contains("left AUTH_URL unset"), "{printed}");
            assert_names_no_other_user(&printed);
        }
    }
}

#[test]
fn a_provider_whose_own_need_names_another_ssh_user_is_added_without_it() {
    let setup = Setup::new();
    let ledger =
        "[needs.ledger]\nrepo = \"ssh://deploy@github.com/acme/ledger\"\nfrom = \"api\"\n\n";
    let auth = app("server", "api", ledger);
    inbox_whose_need_spells(&setup, "github.com/acme/auth", &[("mxv.toml", &auth)]);
    setup.origin("deploy/ledger", &[]);
    for (last, state) in [(&["--dry-run"][..], "would add"), (&[], "added")] {
        let args = [&["add", "-w", "triage", "--needed"][..], last].concat();
        let (exit, document, stderr) = setup.json(&args);
        assert_eq!(exit, 1, "{document}{stderr}");
        assert_eq!(
            rows(&document),
            [
                row("inbox", "auth", state, Some("auth")),
                row("auth", "ledger", "unreachable", None),
            ]
        );
        assert_asks_for_the_address(&document["failures"][0], &document);
        assert!(!setup.workspace().join("ledger").exists());
    }
    assert!(setup.workspace().join("auth").is_dir());
}

#[test]
fn an_add_of_a_need_that_fails_leaves_the_recorded_address() {
    let [over_http, over_ssh] = SPELLED;
    for (provider, chosen) in [(over_http, ""), (over_http, CHOSEN), (over_ssh, CHOSEN)] {
        let setup = Setup::new();
        inbox_whose_need_spells(&setup, provider, &[("mxv.toml", &unmergeable())]);
        if !chosen.is_empty() {
            new_auth(&setup, "first", chosen);
        }
        let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
        assert_eq!(exit, 1, "{provider}: {document}{stderr}");
        assert!(!setup.workspace().join("auth").exists(), "{provider}");
        assert_eq!(recorded(&setup), chosen, "{provider}");
    }
}

/// Runs `call`, a step that mxv printed, with `folder` in place of the
/// placeholder of `--as`, which must succeed.
fn follow(setup: &Setup, call: &str, folder: &str) {
    let words: Vec<&str> = call
        .split(' ')
        .skip(1)
        .map(|word| if word == "<FOLDER>" { folder } else { word })
        .collect();
    done(setup, &words);
}

#[test]
fn the_step_of_a_taken_folder_gives_the_short_form_and_leaves_the_recorded_address() {
    // The need, the short form, the person's address, the origin's directory
    // and its mirror.
    let cases = [
        (
            "http://github.com/acme/x%20y/auth",
            "github.com/acme/x%20y/auth",
            "ssh://git@github.com/acme/x%20y/auth.git",
            "x y/auth",
            "x%2520y/auth.git",
        ),
        (
            "git+ssh://deploy@github.com/acme/auth",
            "github.com/acme/auth",
            CHOSEN,
            "auth",
            "auth.git",
        ),
    ];
    for (provider, short, chosen, origin, mirror) in cases {
        for shared in [true, false] {
            let setup = Setup::new();
            let first = if shared {
                "[needs.a-first]\nrepo = \"github.com/other/auth\"\nfrom = \"api\"\n\n"
            } else {
                ""
            };
            let needs =
                format!("{first}[needs.b-second]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n");
            setup.origin("inbox", &[("mxv.toml", &app("web", "http", &needs))]);
            setup.origin("other/auth", &[]);
            setup.origin(origin, &[]);
            done(
                &setup,
                &["new", "triage", "--repo", "github.com/acme/inbox"],
            );
            assert_eq!(new_auth(&setup, "first", chosen), chosen);
            if !shared {
                fs::create_dir(setup.workspace().join("auth")).unwrap();
            }

            let needed = ["add", "-w", "triage", "--needed"];
            let (exit, document, stderr) = setup.json(&needed);

            assert_eq!(exit, 1, "{document}{stderr}");
            assert_eq!(document["code"], NAME_TAKEN, "{document}");
            let step = format!("mxv add --workspace triage --repo {short} --as <FOLDER>");
            assert_eq!(document["recovery"]["call"], step, "{document}");
            follow(&setup, &step, "sign-in");
            assert_eq!(recorded_of(&setup, mirror), chosen, "{provider}");
            let made = setup.workspace().join("sign-in");
            let made = git(&made, &["config", "--local", "remote.origin.url"]);
            assert_eq!(made.trim(), chosen, "{provider}");
        }
    }
}

#[test]
fn the_step_of_a_taken_folder_leaves_an_origin_without_a_short_form_to_the_caller() {
    let setup = Setup::new();
    let provider = format!("file://{}/origins/auth.git", setup.root().display());
    inbox_whose_need_spells(&setup, &provider, &[]);
    fs::create_dir(setup.workspace().join("auth")).unwrap();
    let (exit, document, stderr) = setup.json(&["add", "-w", "triage", "--needed"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    assert_eq!(
        document["recovery"]["call"],
        "mxv add --workspace triage --repo <PATH|ORIGIN> --as <FOLDER>",
        "{document}"
    );
}

/// Makes the workspace `triage` of an `inbox` whose need of `auth`, spelled as
/// `provider`, stands in the workspace manifest alone, and the file
/// `next.toml`, the workspace manifest of two checkouts.
fn workspace_manifest_whose_need_spells(setup: &Setup, provider: &str) {
    setup.origin(
        "inbox",
        &[
            ("mxv.toml", &app("web", "http", "")),
            ("starmap.toml", &bound("AUTH_URL", "auth", false)),
        ],
    );
    setup.origin("auth", &[("mxv.toml", &app("server", "api", ""))]);
    let needs = format!("[needs.auth]\nrepo = \"{provider}\"\nfrom = \"api\"\n\n");
    let root = setup.root();
    write_text(&root.join("first.toml"), &app("web", "http", &needs));
    write_text(&root.join("next.toml"), "disposable = [\"inbox/cache/\"]\n");
    let inbox = "github.com/acme/inbox";
    done(
        setup,
        &["new", "triage", "--repo", inbox, "--manifest", "first.toml"],
    );
}

#[test]
fn a_need_of_a_workspace_manifest_that_names_another_ssh_user_asks_for_the_persons_address() {
    // The person's `--repo`, before the step and in it. A recorded address
    // also answers the short form.
    for (before, given) in [(None, MINE), (Some(MINE), "github.com/acme/auth")] {
        let setup = Setup::new();
        workspace_manifest_whose_need_spells(&setup, OTHER_USERS[0]);
        setup.origin("me/auth", &[("me.txt", "")]);
        if let Some(address) = before {
            assert_eq!(new_auth(&setup, "first", address), address);
        }

        let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);

        assert_eq!(exit, 1, "{document}{stderr}");
        let code = "mxv::manifest::provided_unknown";
        assert_eq!(document["code"], code, "{document}");
        assert_eq!(document["recovery"]["then"]["call"], OWN_ADDRESS);
        assert!(document["alternatives"].is_null(), "{document}");
        assert_names_no_other_user(&format!("{document}{stderr}"));
        let step = OWN_ADDRESS.replace("<PATH|ORIGIN>", given);
        let words: Vec<&str> = step.split(' ').skip(1).collect();
        done(&setup, &[&words[..], &["--manifest", "next.toml"]].concat());
        assert!(setup.workspace().join("auth/me.txt").is_file());
        assert_eq!(auth_origin(&setup, "triage"), MINE);
        assert_eq!(recorded(&setup), MINE);
    }
}

#[test]
fn a_url_need_of_a_workspace_manifest_is_added_by_the_first_step_of_mxv_up() {
    let setup = Setup::new();
    workspace_manifest_whose_need_spells(&setup, "http://github.com/acme/auth");

    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}{stderr}");
    let code = "mxv::manifest::provided_unknown";
    assert_eq!(document["code"], code, "{document}");
    let step = "mxv add --workspace triage --repo github.com/acme/auth";
    assert_eq!(document["recovery"]["call"], step, "{document}");
    // `mxv add --needed` reads no need of the workspace manifest.
    assert_eq!(
        document["alternatives"],
        serde_json::json!([{
            "kind": "after",
            "repair": "add it once with the URL that you use for it, and mxv remembers that address",
            "then": {"kind": "run", "call": OWN_ADDRESS},
        }]),
        "{document}"
    );
    // The second checkout needs a workspace manifest of two, which the
    // refusal of the step asks for.
    let words: Vec<&str> = step.split(' ').skip(1).collect();
    let (exit, document, stderr) = setup.json(&words);
    assert_eq!(exit, 1, "{document}{stderr}");
    let step = format!("{step} --manifest <FILE>");
    assert_eq!(document["recovery"]["then"]["call"], step, "{document}");
    done(&setup, &[&words[..], &["--manifest", "next.toml"]].concat());
    assert!(setup.workspace().join("auth/.git").is_dir());
    assert_eq!(recorded(&setup), "ssh://git@github.com/acme/auth");
}

#[test]
fn a_folder_with_the_layout_of_a_git_directory_is_no_repository_of_a_step() {
    let setup = Setup::new();
    let folder = "github.com/acme/auth";
    let ran = setup.root().join("ran");
    let config = format!(
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\tfsmonitor = \"touch {}\"\n[remote \"origin\"]\n\turl = ssh://deploy@github.com/acme/auth\n",
        ran.display()
    );
    setup.origin(
        "inbox",
        &[
            (
                "mxv.toml",
                &app("web", "http", &need("auth", "auth", "api")),
            ),
            (&format!("{folder}/HEAD"), "ref: refs/heads/main\n"),
            (&format!("{folder}/config"), &config),
            (&format!("{folder}/objects/.keep"), ""),
            (&format!("{folder}/refs/.keep"), ""),
        ],
    );
    setup.origin("auth", &[("mxv.toml", &app("server", "api", ""))]);
    done(
        &setup,
        &["new", "triage", "--repo", "github.com/acme/inbox"],
    );
    assert_eq!(new_auth(&setup, "first", CHOSEN), CHOSEN);

    for args in [
        &["add", "-w", "triage", "--repo", folder, "--as", "auth"][..],
        &["new", "other", "--repo", folder],
    ] {
        let output = setup
            .command(&[args, &["--json"]].concat())
            .current_dir(setup.workspace().join("inbox"))
            .output()
            .unwrap();
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {document}");
        let code = "mxv::repository::not_found";
        assert!(document.to_string().contains(code), "{args:?}: {document}");
        assert_eq!(recorded(&setup), CHOSEN, "{args:?}");
        assert!(!setup.workspace().join("auth").exists(), "{args:?}");
        assert!(
            !ran.exists(),
            "{args:?}: git ran a command of the folder's config"
        );
    }
    // A need names an origin and never the folder.
    let output = setup
        .command(&["add", "-w", "triage", "--needed"])
        .current_dir(setup.workspace().join("inbox"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(auth_origin(&setup, "triage"), CHOSEN);
    assert_eq!(recorded(&setup), CHOSEN);
    assert!(!ran.exists(), "git ran a command of the folder's config");
    // git itself takes the folder for a repository and runs the command.
    git(
        &setup.workspace().join("inbox").join(folder),
        &["status", "--porcelain"],
    );
    assert!(ran.exists());
}
