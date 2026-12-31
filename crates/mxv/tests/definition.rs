//! End-to-end tests of `mxv definition`, which prints one checkout's
//! service definition. Each test builds repositories, each with a bare
//! origin of its own, in a temporary directory, and runs the built `mxv`
//! binary with its own state directory there. The main repository is the
//! made-up `github.com/acme/app` of the command's mockup: two processes,
//! one container, three services, a need on another repository and one
//! task.

#![cfg(test)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests make their repositories with their files in one commit, and the helper also makes an empty one"
)]
mod support;

#[path = "definition/changed.rs"]
mod changed;
#[path = "definition/inside.rs"]
mod inside;
#[path = "definition/mode.rs"]
mod mode;
#[path = "definition/roles.rs"]
mod roles;
#[path = "definition/secrets.rs"]
mod secrets;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};

/// The manifest of `github.com/acme/app`.
const APP: &str = r#"version = 1
ports = ["http", "ddb"]
routes = ["http"]

[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[service.queue]
kind = "sqs"
queues.jobs = { visibility_timeout_seconds = 120 }
env = { JOBS_QUEUE_URL = "{queue_url.jobs}" }

[service.fixtures]
kind = "s3"
buckets = ["fixtures"]

[containers.dynamodb]
image = "amazon/dynamodb-local:2.5.2"
ports = { 8000 = "ddb" }

[processes.server]
argv = ["./target/debug/server"]
build = ["cargo", "build", "--bin", "server"]
ports = { PORT = "http" }
listen = "http"
env = { RUST_LOG = "info" }
needs = ["db"]
depends_on = ["dynamodb"]
starmap = "crates/server/starmap.toml"

[processes.worker]
argv = ["./target/debug/worker"]
needs = ["db", "queue"]
ready = { log = "^worker ready$", timeout_seconds = 30 }

[tasks.test]
argv = ["cargo", "test"]
needs = ["db", "fixtures"]

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"

[deployed.dispatcher]
url = "https://dispatcher.acme.example"
"#;

/// The server's starmap file: the dispatcher's URL through the need, and
/// a secret.
const SERVER_SPEC: &str = r#"[variables.DISPATCHER_URL]
purpose = "The dispatcher's URL."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }

[variables.MAIL_TOKEN]
purpose = "The token that the server sends mail with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
"#;

/// A temporary directory with repositories and a state directory.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the clone `<name>` of a bare origin of its own, whose one
    /// commit on `main` holds `files`, each a path and its text, and sets
    /// the clone's `origin` to `origin`.
    fn repository(&self, name: &str, files: &[(&str, &str)], origin: &str) -> PathBuf {
        let root = self.root();
        let clone = root.join(name);
        fs::create_dir_all(&clone).unwrap();
        git(&clone, &["init", "--quiet", "--initial-branch=main"]);
        for (path, text) in files {
            write_text(&clone.join(path), text);
            git(&clone, &["add", path]);
        }
        git(
            &clone,
            &["commit", "--quiet", "--allow-empty", "-m", "Start"],
        );
        git(&clone, &["remote", "add", "origin", origin]);
        clone
    }

    /// Makes the repository `github.com/acme/app` in the clone `app`.
    fn app(&self) -> PathBuf {
        self.repository(
            "app",
            &[
                ("mxv.toml", APP),
                ("crates/server/starmap.toml", SERVER_SPEC),
            ],
            "https://github.com/acme/app.git",
        )
    }

    /// Returns the command `mxv` with `args`, run in the temporary
    /// directory with a home and base directories of its own.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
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

    /// Runs `mxv` with `args` in text, and returns the exit code, standard
    /// output and standard error.
    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Returns the definition that `mxv definition --repo app` with
    /// `args` prints in JSON, after checking that it exits 0.
    fn definition(&self, args: &[&str]) -> Value {
        let mut all = vec!["definition", "--repo", "app"];
        all.extend(args);
        let (exit, document, stderr) = self.json(&all);
        assert_eq!(exit, 0, "{document}{stderr}");
        assert_eq!(document["schema"], "mxv/definition/v1", "{document}");
        document["data"].clone()
    }
}

/// Writes `text` to `path`, with the directories above it, as a person
/// editing a checkout by hand would.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of a checkout that a person would write by hand"
)]
fn write_text(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Returns the names of the members of `list`, each an object with a
/// `name` or an `address`.
fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| {
            item.get("name")
                .or_else(|| item.get("address"))
                .and_then(Value::as_str)
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn the_definition_of_a_checkout_prints_its_service_needs_units_and_tasks_in_text() {
    let setup = Setup::new();
    setup.app();
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let digest = setup.definition(&[])["digest"].as_str().unwrap().to_owned();
    let commit = git(&setup.root().join("app"), &["rev-parse", "HEAD"]);
    let expected = format!(
        "service    github.com/acme/app\ncommit     {short}\nmode       production\ndigest     {digest}\n\nwarnings\n  \"mxv.toml\":45: mxv::deployed::ignored: mxv ignores the [deployed.*] tables of a checkout's own mxv.toml, because only the workspace manifest marks a provider as deployed\n\nunits\n  address                       form     ports  needs                variables\n  github.com/acme/app#dynamodb  image    ddb    -                    0\n  github.com/acme/app#server    command  http   db, dispatcher-http  5, 1 secret\n  github.com/acme/app#worker    command  -      db, queue            2\n\nneeds\n  name             kind            provider                    used by\n  db               mxv/postgres@1  -                           server, worker\n  dispatcher-http  -               github.com/acme/dispatcher  server\n  fixtures         mxv/s3@1        -                           tasks only\n  queue            mxv/sqs@1       -                           worker\n\nprovides\n  (none)\n\ntasks\n  name  needs\n  test  db, fixtures\n",
        short = commit.get(..12).unwrap(),
    );
    assert_eq!(stdout, expected);
    assert_eq!(
        stderr,
        "`mxv definition --repo app --json` prints every field, and `mxv schemas show mxv/definition/v1` prints the schema.\n"
    );
}

#[test]
fn one_unit_prints_that_unit_with_the_needs_it_uses_and_no_tasks() {
    let setup = Setup::new();
    setup.app();
    let whole = setup.definition(&[]);
    let server = setup.definition(&["--unit", "server"]);
    assert_eq!(server["selection"], json!(["server"]), "{server}");
    assert_eq!(names(&server["units"]), ["github.com/acme/app#server"]);
    assert_eq!(names(&server["needs"]), ["db", "dispatcher-http"]);
    assert_eq!(
        server["kinds_used"],
        json!([{"kind": "mxv/postgres", "version": "1.0", "digest": null}])
    );
    assert_eq!(server["tasks"], json!([]));
    assert_eq!(server["checkout_needs"], json!([]));
    assert_ne!(server["digest"], whole["digest"]);
    assert_eq!(whole["selection"], Value::Null);
    let (exit, stdout, _) = setup.text(&["definition", "--repo", "app", "--unit", "server"]);
    assert_eq!(exit, 0, "{stdout}");
    assert!(stdout.contains("\nselection  server\n"), "{stdout}");
    assert!(!stdout.contains("\ntasks\n"), "{stdout}");
    let both = setup.definition(&["--unit", "worker", "--unit", "server"]);
    assert_eq!(both["selection"], json!(["server", "worker"]), "{both}");
}

#[test]
fn the_json_of_a_process_and_a_container_holds_what_a_deployer_runs() {
    let setup = Setup::new();
    let app = setup.app();
    let data = setup.definition(&[]);
    assert_eq!(data["service"], "github.com/acme/app");
    assert_eq!(
        data["commit"],
        git(&app, &["rev-parse", "HEAD"]).trim(),
        "{data}"
    );
    assert_eq!(data["dirty"], false);
    let units = data["units"].as_array().unwrap();
    assert_eq!(
        units[0],
        json!({
            "address": "github.com/acme/app#dynamodb",
            "form": "image",
            "image": "amazon/dynamodb-local:2.5.2",
            "command": null,
            "volumes": {},
            "owner": null,
            "publishes": [{"container": 8000, "port": "ddb"}],
            "ports": ["ddb"],
            "routes": [],
            "ready": {"port": "ddb", "timeout_seconds": 60},
            "depends_on": [],
            "needs": [],
            "starmap": null,
            "variables": []
        })
    );
    let server = &units[1];
    assert_eq!(server["form"], "command");
    assert_eq!(server["argv"], json!(["./target/debug/server"]));
    assert_eq!(
        server["build"],
        json!(["cargo", "build", "--bin", "server"])
    );
    assert_eq!(server["cwd"], ".");
    assert_eq!(server["ports"], json!(["http"]));
    assert_eq!(server["listen"], "http");
    assert_eq!(server["routes"], json!(["http"]));
    assert_eq!(
        server["ready"],
        json!({"port": "http", "timeout_seconds": 60})
    );
    assert_eq!(server["depends_on"], json!(["dynamodb"]));
    assert_eq!(server["needs"], json!(["db", "dispatcher-http"]));
    assert_eq!(server["starmap"]["path"], "crates/server/starmap.toml");
    assert_eq!(
        server["variables"],
        json!([
            {"name": "DATABASE_URL", "secret": false, "required": true, "fed_by": ["need:db.url"]},
            {"name": "DISPATCHER_URL", "secret": false, "required": true, "fed_by": ["need:dispatcher-http.url"]},
            {"name": "MAIL_TOKEN", "secret": true, "required": true, "fed_by": ["environment"]},
            {"name": "PORT", "secret": false, "required": true, "fed_by": ["port:http"]},
            {"name": "RUST_LOG", "secret": false, "required": true, "fed_by": ["constant"]}
        ])
    );
    let worker = &units[2];
    assert_eq!(worker["build"], Value::Null);
    assert_eq!(worker["listen"], Value::Null);
    assert_eq!(
        worker["ready"],
        json!({"log": "^worker ready$", "timeout_seconds": 30})
    );
    assert_eq!(worker["starmap"], Value::Null);
}

#[test]
fn the_needs_name_each_service_with_its_kind_and_params_and_each_need_with_its_provider() {
    let setup = Setup::new();
    setup.app();
    let data = setup.definition(&[]);
    assert_eq!(
        data["needs"],
        json!([
            {"name": "db", "kind": "mxv/postgres@1", "params": {}},
            {"name": "dispatcher-http", "kind": null, "provider": {"repo": "github.com/acme/dispatcher"}, "from": "http"},
            {"name": "fixtures", "kind": "mxv/s3@1", "params": {"buckets": ["fixtures"]}},
            {"name": "queue", "kind": "mxv/sqs@1", "params": {"queues": {"jobs": {"visibility_timeout_seconds": 120}}}}
        ])
    );
    assert_eq!(
        data["kinds_used"],
        json!([
            {"kind": "mxv/postgres", "version": "1.0", "digest": null},
            {"kind": "mxv/s3", "version": "1.0", "digest": null},
            {"kind": "mxv/sqs", "version": "1.0", "digest": null}
        ])
    );
    assert_eq!(
        data["tasks"],
        json!([{"name": "test", "argv": ["cargo", "test"], "dir": ".", "needs": ["db", "fixtures"]}])
    );
    assert_eq!(data["checkout_needs"], json!(["fixtures"]));
    assert_eq!(data["provides"], json!([]));
}

#[test]
fn a_contract_need_names_its_contract_as_kind_and_a_socket_provide_is_workspace_only() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[(
            "mxv.toml",
            "version = 1\n[processes.daemon]\nargv = [\"./daemon\"]\n\n[provides.control]\nkind = \"socket\"\nunit = \"daemon\"\npath = \"run/control.sock\"\n\n[needs.mail]\ncontract = \"acme-mail\"\nfrom = \"smtp\"\n",
        )],
        "git@github.com:acme/app.git",
    );
    let data = setup.definition(&[]);
    assert_eq!(
        data["needs"],
        json!([{"name": "mail", "kind": "acme-mail", "provider": null, "from": "smtp"}])
    );
    assert_eq!(
        data["provides"],
        json!([{"name": "control", "kind": "socket", "unit": "daemon", "path": "run/control.sock", "workspace_only": true}])
    );
}

#[test]
fn a_directory_outside_git_fails_as_not_a_checkout_and_a_subdirectory_reads_its_checkout() {
    let setup = Setup::new();
    let app = setup.app();
    fs::create_dir_all(setup.root().join("nowhere")).unwrap();
    let (exit, document, _) = setup.json(&["definition", "--repo", "nowhere"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::definition::not_a_checkout",
        "{document}"
    );
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "nowhere"]);
    assert_eq!(exit, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr.contains(
            "is missing or is outside any git checkout, so mxv prints no definition of it"
        ),
        "{stderr}"
    );
    let (exit, document, stderr) = setup.json(&["definition", "--repo", "app/crates/server"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(document["data"]["service"], "github.com/acme/app");
    let output = setup
        .command(&["definition", "--json"])
        .current_dir(app.join("crates"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn a_missing_or_local_origin_fails_as_no_origin_and_a_hosted_one_names_the_service() {
    let setup = Setup::new();
    let bare = setup.repository("bare", &[("mxv.toml", "version = 1\n")], "../x.git");
    git(&bare, &["remote", "remove", "origin"]);
    let (exit, document, _) = setup.json(&["definition", "--repo", "bare"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::definition::no_origin");
    setup.repository("local", &[], "/srv/git/local.git");
    let (exit, document, _) = setup.json(&["definition", "--repo", "local"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::definition::no_origin");
    assert!(
        document["message"]
            .as_str()
            .unwrap()
            .ends_with("so mxv cannot name its service"),
        "{document}"
    );
    setup.repository(
        "hosted",
        &[],
        "https://someone:hunter2-token@github.com/acme/hosted.git",
    );
    let (exit, document, stderr) = setup.json(&["definition", "--repo", "hosted"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(document["data"]["service"], "github.com/acme/hosted");
    assert!(!document.to_string().contains("hunter2"), "{document}");
}

#[test]
fn an_undeclared_unit_fails_as_unknown_unit_and_names_the_declared_ones() {
    let setup = Setup::new();
    setup.app();
    let (exit, document, _) = setup.json(&["definition", "--repo", "app", "--unit", "web"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::definition::unknown_unit");
    assert_eq!(
        document["message"],
        "mxv.toml declares no process or container named `web`; it declares `dynamodb`, `server` and `worker`"
    );
    assert_eq!(document["fields"], json!({"unit": "web"}));
    assert_eq!(document["recovery"]["kind"], "run");
    assert_eq!(document["recovery"]["call"], "mxv definition --repo app");
    let output = setup
        .command(&["definition", "--unit", "web", "--json"])
        .current_dir(setup.root().join("app"))
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["recovery"]["call"], "mxv definition", "{document}");
}

#[test]
fn a_refused_needs_table_or_a_local_provider_fails_as_incomplete_with_a_cause_for_each() {
    let setup = Setup::new();
    let manifest = "version = 1\n[processes.server]\nargv = [\"./server\"]\n\n[needs.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\nas = \"DISPATCHER_URL\"\n\n[needs.auth]\nrepo = \"/srv/git/auth.git\"\nfrom = \"http\"\n";
    setup.repository(
        "app",
        &[("mxv.toml", manifest)],
        "https://github.com/acme/app",
    );
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{stdout}{stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with(
            "error: mxv refuses 2 tables of mxv.toml, so a definition would leave them out\n  cause: \"mxv.toml\":5: mxv::needs::moved: "
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("\n  cause: \"mxv.toml\":10: mxv::needs::invalid: "),
        "{stderr}"
    );
    assert!(
        stderr.contains("code:  mxv::definition::incomplete"),
        "{stderr}"
    );
    assert!(!stderr.contains("/srv/git"), "{stderr}");
}

#[test]
fn a_deployed_table_and_a_near_miss_table_warn_and_the_command_exits_0() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[(
            "mxv.toml",
            "version = 1\n[proceses.web]\nargv = [\"./web\"]\n\n[deployed.auth]\nurl = \"https://auth.acme.example\"\n",
        )],
        "https://github.com/acme/app",
    );
    let data = setup.definition(&[]);
    let codes: Vec<&str> = data["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| warning["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["mxv::manifest::ignored_table", "mxv::deployed::ignored"]
    );
}

#[test]
fn a_mistake_that_the_manifest_accepts_warns_with_its_code_and_line_and_the_command_exits_0() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[(
            "mxv.toml",
            "ports = [\"web\", \"ghost\"]\nroutes = [\"ghost\"]\n\n[processes.web]\nargv = [\"serve\", \"{port.web}\", \"$PORT\"]\nports = { PORT = \"web\" }\n\n[workspace]\nrepo = [\"github.com/acme/auth\"]\n",
        )],
        "https://github.com/acme/app",
    );
    let data = setup.definition(&[]);
    let told: Vec<(&str, u64)> = data["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| {
            (
                warning["code"].as_str().unwrap(),
                warning["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("mxv::manifest::unserved_route", 2),
            ("mxv::manifest::port_placeholder", 5),
            ("mxv::manifest::variable_word", 5),
            ("mxv::manifest::workspace_table", 9),
        ]
    );
}

#[test]
fn a_missing_starmap_file_fails_with_the_code_that_mxv_prints_for_it_today() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[(
            "mxv.toml",
            "version = 1\n[processes.server]\nargv = [\"./server\"]\nstarmap = \"server/starmap.toml\"\n",
        )],
        "https://github.com/acme/app",
    );
    let (exit, document, _) = setup.json(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::starmap_file",
        "{document}"
    );
}

#[test]
fn a_checkout_without_a_manifest_prints_empty_lists() {
    let setup = Setup::new();
    setup.repository(
        "app",
        &[("README.md", "App.\n")],
        "https://github.com/acme/app",
    );
    let data = setup.definition(&[]);
    for field in [
        "kinds_used",
        "needs",
        "provides",
        "units",
        "tasks",
        "checkout_needs",
        "warnings",
    ] {
        assert_eq!(data[field], json!([]), "{field} of {data}");
    }
}

#[test]
fn a_new_commit_reordered_keys_and_a_moved_warning_keep_the_digest_and_a_changed_starmap_file_does_not()
 {
    let setup = Setup::new();
    let app = setup.app();
    let before = setup.definition(&[]);
    let reordered = APP
        .replace(
            "needs = [\"db\"]\ndepends_on = [\"dynamodb\"]\n",
            "depends_on = [\"dynamodb\"]\nneeds = [\"db\"]\n",
        )
        .replace(
            "\n[deployed.dispatcher]\nurl = \"https://dispatcher.acme.example\"\n",
            "",
        );
    let moved = format!(
        "{}\n[deployed.dispatcher]\nurl = \"https://dispatcher.acme.example\"\n",
        reordered.replacen("version = 1\n", "version = 1\n\n\n", 1)
    );
    assert_ne!(moved, APP);
    write_text(&app.join("mxv.toml"), &moved);
    git(&app, &["commit", "--quiet", "--all", "-m", "Reorder"]);
    let after = setup.definition(&[]);
    assert_ne!(after["commit"], before["commit"]);
    assert_ne!(after["warnings"], before["warnings"]);
    assert_eq!(after["digest"], before["digest"]);
    write_text(
        &app.join("crates/server/starmap.toml"),
        &SERVER_SPEC.replace("The dispatcher's URL.", "Where the dispatcher is."),
    );
    let changed = setup.definition(&[]);
    assert_eq!(changed["dirty"], true);
    assert_ne!(changed["digest"], before["digest"]);
    let (_, stdout, _) = setup.text(&["definition", "--repo", "app"]);
    assert!(
        stdout.contains(" (the working tree has changes)\n"),
        "{stdout}"
    );
}

#[test]
fn a_checkout_before_its_first_commit_has_a_null_commit() {
    let setup = Setup::new();
    let app = setup.root().join("app");
    fs::create_dir_all(&app).unwrap();
    git(&app, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &app,
        &["remote", "add", "origin", "https://github.com/acme/app"],
    );
    let data = setup.definition(&[]);
    assert_eq!(data["commit"], Value::Null);
    let (_, stdout, _) = setup.text(&["definition", "--repo", "app"]);
    assert!(stdout.contains("\ncommit     (none)\n"), "{stdout}");
}

#[test]
fn the_command_changes_no_file_of_the_checkout_and_writes_only_its_usage_log() {
    let setup = Setup::new();
    let app = setup.app();
    let index = fs::metadata(app.join(".git/index"))
        .unwrap()
        .modified()
        .unwrap();
    let _ = setup.definition(&[]);
    let _ = setup.text(&["definition", "--repo", "app", "--unit", "server"]);
    assert_eq!(
        fs::metadata(app.join(".git/index"))
            .unwrap()
            .modified()
            .unwrap(),
        index
    );
    assert_eq!(git(&app, &["status", "--porcelain", "--ignored"]), "");
    let mut written: Vec<PathBuf> = Vec::new();
    for base in ["state", "data", "config", "home", "workspaces"] {
        let dir = setup.root().join(base);
        if dir.exists() {
            for entry in walk(&dir) {
                written.push(entry.strip_prefix(setup.root()).unwrap().to_path_buf());
            }
        }
    }
    // crumbkit's usage log keeps its lines, its key and its lock in mxv's
    // state directory for every command.
    assert_eq!(
        written,
        ["usage.jsonl", "usage.key", "usage.lock"]
            .map(|file| PathBuf::from("state/mxv").join(file))
    );
}

/// Returns every file below `dir`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test lists the files that a run of mxv left, which no store module of the test holds"
)]
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files.sort();
    files
}

#[test]
fn the_document_of_definition_matches_its_committed_schema_which_has_no_fractional_number() {
    let committed = include_str!("golden/schemas/mxv-definition-v1.json");
    assert!(!committed.contains("\"number\""), "{committed}");
    let setup = Setup::new();
    setup.app();
    let output = setup
        .command(&["schemas", "show", "mxv/definition/v1", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let shown: Value = serde_json::from_slice(&output.stdout).unwrap();
    let committed: Value = serde_json::from_str(committed).unwrap();
    assert_eq!(shown["data"][0]["schema"], committed, "{shown}");
}

#[test]
fn a_checkout_whose_origin_has_a_refused_host_is_told_why() {
    let setup = Setup::new();
    let clone = setup.repository(
        "app",
        &[("mxv.toml", "version = 1\n")],
        "https://gitea.b\u{fc}cher.example/acme/app",
    );
    let (exit, document, _) = setup.json(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::definition::no_origin");
    assert_eq!(
        document["message"],
        format!(
            "the origin of the checkout \"{}\" is a URL whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone, so mxv cannot name its service",
            clone.display()
        ),
        "{document}"
    );
    let (exit, stdout, stderr) = setup.text(&["definition", "--repo", "app"]);
    assert_eq!(exit, 1, "{stdout}{stderr}");
    assert!(!stderr.contains("names a hosted repository"), "{stderr}");
    assert!(!stderr.contains('\u{fc}'), "{stderr}");
}
