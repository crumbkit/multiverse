//! End-to-end tests of the `[needs.*]` and `[provides.*]` tables of
//! `mxv.toml` and of the checks of a start's dependency plan. Each test
//! builds repositories, each with a bare origin of its own, in a temporary
//! directory, and runs the built `mxv` binary with its own state directory
//! and workspace root there. The repositories are those of case A of the
//! example company: a harness, a dispatcher, an agent and an auth service.

#![cfg(test)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests make their repositories with their files in one commit, and the helper also makes an empty one"
)]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

#[path = "needs/leaks.rs"]
mod leaks;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};
use crate::test_ports::PortBlock;

/// A temporary directory with repositories, a workspace root, a state
/// directory and a block of host ports.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The host ports that `mxv up` allocates from.
    ports: PortBlock,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let setup = Self {
            dir,
            ports: PortBlock::claim(),
        };
        let config = setup.root().join("config/mxv/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        write_text(&config, &setup.ports.config_line());
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Makes the clone `<name>` of a bare origin `<name>.git` of its own,
    /// whose one commit on `main` holds `files`, each a path and its text.
    fn repository(&self, name: &str, files: &[(&str, &str)]) {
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
        let origin = format!("{name}.git");
        let seed_name = format!("{name}-seed");
        git(&root, &["clone", "--quiet", "--bare", &seed_name, &origin]);
        fs::remove_dir_all(&seed).unwrap();
        git(&root, &["clone", "--quiet", &origin, name]);
        git(
            &root.join(name),
            &["remote", "set-url", "origin", &format!("../{origin}")],
        );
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

    /// Creates the workspace `triage` with a checkout of each of
    /// `checkouts`, and returns its directory.
    fn workspace(&self, checkouts: &[&str]) -> PathBuf {
        let mut args = vec!["new", "triage"];
        for checkout in checkouts {
            args.extend(["--repo", checkout]);
        }
        let (exit, document, _) = self.json(&args);
        assert_eq!(exit, 0, "{document}");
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

/// Returns the manifest of an app whose one process `unit` listens on
/// `port`, is ready once it prints `ready`, and declares `needs`, the text
/// of its `[needs.*]` tables.
fn app(unit: &str, port: &str, variable: &str, needs: &str) -> String {
    format!(
        "version = 1\nports = [\"{port}\"]\n\n[processes.{unit}]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = {{ {variable} = \"{port}\" }}\nlisten = \"{port}\"\nready = {{ log = \"^ready$\" }}\n\n{needs}"
    )
}

/// Returns a `[needs.<name>]` table that names `repo` and `from`.
fn need(name: &str, repo: &str, from: &str) -> String {
    format!("[needs.{name}]\nrepo = \"github.com/acme/{repo}\"\nfrom = \"{from}\"\n\n")
}

/// Returns a starmap file entry that declares `name` as provided with the
/// bind `bind`, required unless `optional`.
fn provided(name: &str, bind: &str, optional: bool) -> String {
    let unset = if optional { "optional" } else { "required" };
    format!(
        "[variables.{name}]\npurpose = \"A value of another service.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {bind}\n\n"
    )
}

/// Returns a starmap entry whose bind is the URL of `app`.
fn url(name: &str, app: &str, optional: bool) -> String {
    provided(
        name,
        &format!(r#"{{ provided = "multiverse/url", app = "{app}" }}"#),
        optional,
    )
}

/// Returns a starmap entry whose bind is the port of the own process
/// `process`.
fn own_port(name: &str, process: &str) -> String {
    provided(
        name,
        &format!(r#"{{ provided = "multiverse/port", process = "{process}" }}"#),
        false,
    )
}

impl Setup {
    /// Makes the four repositories of case A, each with its `mxv.toml`,
    /// whose needs name only their providers, and its `starmap.toml`.
    fn case_a(&self) {
        let harness = app(
            "runner",
            "http",
            "HARNESS_PORT",
            &(need("dispatcher-http", "dispatcher", "http") + &need("agent-http", "agent", "http")),
        );
        let harness_spec = own_port("HARNESS_PORT", "runner")
            + &url("DISPATCHER_URL", "dispatcher/api", false)
            + &url("AGENT_URL", "agent/worker", false);
        self.repository(
            "harness",
            &[("mxv.toml", &harness), ("starmap.toml", &harness_spec)],
        );
        let dispatcher = app(
            "api",
            "http",
            "DISPATCHER_PORT",
            &(need("agent-http", "agent", "http")
                + &need("auth-api", "auth", "api")
                + &need("harness-events", "harness", "http")),
        );
        let dispatcher_spec = own_port("DISPATCHER_PORT", "api")
            + &url("AGENT_URL", "agent/worker", false)
            + &url("AUTH_API_URL", "auth/server", false)
            + &url("HARNESS_EVENTS_URL", "harness/runner", true);
        self.repository(
            "dispatcher",
            &[
                ("mxv.toml", &dispatcher),
                ("starmap.toml", &dispatcher_spec),
            ],
        );
        let agent = app(
            "worker",
            "http",
            "AGENT_PORT",
            &(need("dispatcher-http", "dispatcher", "http")
                + &need("auth-api", "auth", "api")
                + &need("billing-api", "billing", "api")),
        );
        let agent_spec = own_port("AGENT_PORT", "worker")
            + &url("DISPATCHER_URL", "dispatcher/api", false)
            + &url("AUTH_API_URL", "auth/server", false)
            + &url("BILLING_URL", "billing/api", true);
        self.repository(
            "agent",
            &[("mxv.toml", &agent), ("starmap.toml", &agent_spec)],
        );
        let auth = app("server", "api", "AUTH_PORT", "");
        self.repository(
            "auth",
            &[
                ("mxv.toml", &auth),
                ("starmap.toml", &own_port("AUTH_PORT", "server")),
            ],
        );
    }
}

#[test]
fn up_of_case_as_four_checkouts_passes_every_check_and_starts_every_unit() {
    let setup = Setup::new();
    setup.case_a();
    setup.workspace(&["harness", "dispatcher", "agent", "auth"]);
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let rows = document["data"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{document}");
    let text = document.to_string() + &stderr;
    assert!(!text.contains("mxv::needs::"), "{text}");
    assert!(!text.contains("mxv::plan::check"), "{text}");
    let (exit, status, _) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert!(!status.to_string().contains("mxv::needs::"), "{status}");
}

/// The manifest of one app whose process `web` is ready once it prints
/// `ready`, with `extra` after it.
fn single(extra: &str) -> String {
    format!(
        "[processes.web]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = {{ log = \"^ready$\" }}\n\n{extra}"
    )
}

#[test]
fn a_refused_needs_table_warns_in_status_and_show_and_up_still_starts() {
    let setup = Setup::new();
    setup.repository(
        "shelf",
        &[(
            "mxv.toml",
            &single(
                "[needs.agent-http]\nrepo = \"github.com/acme/agent\"\nfrom = \"http\"\nas = \"AGENT_URL\"\n",
            ),
        )],
    );
    setup.workspace(&["shelf"]);
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert!(stderr.contains("mxv::needs::moved"), "{stderr}");
    let (exit, status, _) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    let status = status.to_string();
    assert!(status.contains("mxv::needs::moved"), "{status}");
    assert!(status.contains(r#"mxv.toml\":5"#), "{status}");
    let (exit, shown, _) = setup.json(&["show", "triage"]);
    assert_eq!(exit, 0, "{shown}");
    assert!(shown.to_string().contains("mxv::needs::moved"), "{shown}");
}

#[test]
fn a_need_for_a_shared_service_warns_with_service_keys_and_up_still_starts() {
    let setup = Setup::new();
    setup.repository(
        "shelf",
        &[("mxv.toml", &single("[needs.db]\nkind = \"postgres\"\n"))],
    );
    setup.workspace(&["shelf"]);
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert!(stderr.contains("mxv::needs::service_keys"), "{stderr}");
    let (_, status, _) = setup.json(&["status", "-w", "triage"]);
    assert!(
        status.to_string().contains("mxv::needs::service_keys"),
        "{status}"
    );
}

#[test]
fn a_manifest_value_for_a_secret_fails_only_its_unit_and_its_dependants_and_others_start() {
    let setup = Setup::new();
    let manifest = r#"[processes.web]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
build = ["sh", "-c", "touch built"]
env = { API_TOKEN = "hunter2-literal" }
ready = { log = "^ready$" }
starmap = "web/starmap.toml"

[processes.front]
argv = ["sh", "-c", "touch front-started; echo ready; exec sleep 60"]
ready = { log = "^ready$" }
depends_on = ["web"]

[processes.notes]
argv = ["sh", "-c", "touch notes-started; echo ready; exec sleep 60"]
ready = { log = "^ready$" }
"#;
    let spec = "[variables.API_TOKEN]\npurpose = \"The token the shelf sends.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";
    setup.repository(
        "shelf",
        &[("mxv.toml", manifest), ("web/starmap.toml", spec)],
    );
    let workspace = setup.workspace(&["shelf"]);
    let (exit, document, stderr) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    let failure = &failures[0];
    assert_eq!(
        failure["code"], "mxv::secret::set_in_manifest",
        "{document}"
    );
    assert_eq!(failure["key"], "web", "{document}");
    assert_eq!(failure["fields"]["unit"], "web", "{document}");
    assert_eq!(failure["fields"]["variable"], "API_TOKEN", "{document}");
    let said = failure.to_string();
    assert!(said.contains("take API_TOKEN out of the env"), "{document}");
    let row = |name: &str| {
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name} in {document}"))
            .clone()
    };
    assert_eq!(row("notes")["state"], "running", "{document}");
    let front = row("front");
    assert_ne!(front["state"], "running", "{document}");
    assert!(
        front["notes"].to_string().contains("depends on web"),
        "{document}"
    );
    assert!(
        !(document.to_string() + &stderr).contains("hunter2-literal"),
        "{document}{stderr}"
    );
    let checkout = workspace.join("shelf");
    assert!(checkout.join("notes-started").exists());
    assert!(!checkout.join("front-started").exists());
    assert!(!checkout.join("built").exists());
}

/// The harness of case A for `mxv needs`: its process `runner` binds the
/// need `dispatcher-http` by name, and it declares a need for a shared
/// service, which the parser refuses.
const NEEDS_HARNESS: &str = r#"version = 1
ports = ["http"]

[processes.runner]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ports = { HARNESS_PORT = "http" }
listen = "http"

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"

[needs.db]
kind = "postgres"
"#;

/// The harness's starmap file: the dispatcher's URL through the need, and
/// a secret whose reference must never be printed.
const NEEDS_HARNESS_SPEC: &str = r#"[variables.DISPATCHER_URL]
purpose = "The dispatcher's URL."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }

[variables.CLIENT_SECRET]
purpose = "The client secret that the harness signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-client/credential" }
"#;

/// The dispatcher of case A for `mxv needs`: a routed port that its `api`
/// listens on, and a socket that its `daemon` serves.
const NEEDS_DISPATCHER: &str = r#"version = 1
ports = ["http"]
routes = ["http"]

[processes.api]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ports = { DISPATCHER_PORT = "http" }
listen = "http"

[processes.daemon]
argv = ["sh", "-c", "echo ready; exec sleep 60"]

[provides.deadband-socket]
kind = "socket"
unit = "daemon"
path = "run/deadband.sock"
"#;

impl Setup {
    /// Makes the harness and the dispatcher of case A for `mxv needs`,
    /// with hosted origins, the harness's with a password in its URL.
    fn needs_case(&self) {
        self.repository(
            "harness",
            &[
                ("mxv.toml", NEEDS_HARNESS),
                ("starmap.toml", NEEDS_HARNESS_SPEC),
            ],
        );
        self.origin(
            "harness",
            "https://someone:hunter2-token@github.com/acme/harness.git",
        );
        self.repository("dispatcher", &[("mxv.toml", NEEDS_DISPATCHER)]);
        self.origin("dispatcher", "git@github.com:acme/dispatcher.git");
    }

    /// Sets the URL of the `origin` of the clone `name` to `url`.
    fn origin(&self, name: &str, url: &str) {
        git(
            &self.root().join(name),
            &["remote", "set-url", "origin", url],
        );
    }

    /// Returns the row of `document` whose `dir` is the clone `name`.
    fn row(&self, document: &Value, name: &str) -> Value {
        let dir = self.root().join(name).display().to_string();
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["dir"] == dir.as_str())
            .unwrap_or_else(|| panic!("no row {dir} in {document}"))
            .clone()
    }
}

#[test]
fn needs_of_the_harness_and_the_dispatcher_prints_the_need_with_its_variable_and_each_provide() {
    let setup = Setup::new();
    setup.needs_case();
    let (exit, document, stderr) =
        setup.json(&["needs", "--repo", "harness", "--repo", "dispatcher"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(document["schema"], "mxv/needs/v1", "{document}");
    let harness = setup.row(&document, "harness");
    assert_eq!(harness["origin"], "github.com/acme/harness", "{document}");
    assert_eq!(
        harness["needs"],
        serde_json::json!([{
            "name": "dispatcher-http",
            "repo": "github.com/acme/dispatcher",
            "from": "http",
            "file": "mxv.toml",
            "line": 9,
            "variables": [{
                "name": "DISPATCHER_URL",
                "unit": "runner",
                "file": "starmap.toml",
                "required": true
            }]
        }]),
        "{document}"
    );
    let dispatcher = setup.row(&document, "dispatcher");
    assert_eq!(
        dispatcher["origin"], "github.com/acme/dispatcher",
        "{document}"
    );
    assert_eq!(dispatcher["needs"], serde_json::json!([]), "{document}");
    assert_eq!(
        dispatcher["provides"],
        serde_json::json!([
            {"name": "http", "kind": "port", "unit": "api"},
            {"name": "http", "kind": "route", "unit": "api"},
            {"name": "api", "kind": "unit", "unit": "api"},
            {"name": "daemon", "kind": "unit", "unit": "daemon"},
            {"name": "deadband-socket", "kind": "socket", "unit": "daemon",
             "path": "run/deadband.sock", "file": "mxv.toml", "line": 13}
        ]),
        "{document}"
    );
}

#[test]
fn a_refused_table_is_a_warning_with_its_code_and_a_checkout_without_a_manifest_prints_empty_lists()
{
    let setup = Setup::new();
    setup.needs_case();
    setup.repository("notes", &[("README.md", "Notes.\n")]);
    setup.origin("notes", "https://github.com/acme/notes");
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "harness", "--repo", "notes"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let warnings = setup.row(&document, "harness")["warnings"].clone();
    let [warning] = warnings.as_array().unwrap().as_slice() else {
        panic!("{document}");
    };
    assert_eq!(warning["code"], "mxv::needs::service_keys", "{document}");
    assert_eq!(warning["file"], "mxv.toml", "{document}");
    assert_eq!(warning["line"], 13, "{document}");
    assert!(
        warning["message"].as_str().unwrap().contains("`db`"),
        "{document}"
    );
    let notes = setup.row(&document, "notes");
    assert_eq!(notes["origin"], "github.com/acme/notes", "{document}");
    for field in ["needs", "provides", "warnings"] {
        assert_eq!(notes[field], serde_json::json!([]), "{field} of {document}");
    }
}

/// Returns the text that `mxv needs` prints for one checkout at `dir`: a
/// header and a row whose last three cells are `cells`.
fn needs_table(dir: &str, cells: [&str; 3]) -> String {
    let [origin, needs, provides] = cells;
    let (dir_width, origin_width) = (dir.len(), origin.len());
    let needs_width = needs.len().max("NEEDS".len());
    format!(
        "{:<dir_width$}  {:<origin_width$}  {:<needs_width$}  PROVIDES\n\
         {dir}  {origin}  {needs:<needs_width$}  {provides}\n",
        "DIR", "ORIGIN", "NEEDS"
    )
}

#[test]
fn a_checkout_that_needs_and_provides_nothing_says_none_in_text_and_holds_empty_lists_in_json() {
    let setup = Setup::new();
    setup.repository("notes", &[("README.md", "Notes.\n")]);
    setup.origin("notes", "https://github.com/acme/notes");
    let output = setup
        .command(&["needs", "--repo", "notes"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let dir = setup.root().join("notes").display().to_string();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        needs_table(&dir, ["github.com/acme/notes", "none", "none"])
    );
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "notes"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        document["data"],
        serde_json::json!([{
            "dir": dir,
            "origin": "github.com/acme/notes",
            "needs": [],
            "provides": [],
            "warnings": []
        }])
    );
    let (exit, document, stderr) =
        setup.json(&["needs", "--repo", "notes", "--fields", "needs,provides"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    assert_eq!(
        document["data"],
        serde_json::json!([{"needs": [], "provides": []}])
    );
}

#[test]
fn a_checkout_with_needs_and_provides_prints_each_list_as_compact_json_in_text() {
    let setup = Setup::new();
    setup.repository(
        "agent",
        &[(
            "mxv.toml",
            &app("web", "http", "PORT", &need("auth", "auth", "api")),
        )],
    );
    setup.origin("agent", "https://github.com/acme/agent");
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "agent"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let row = setup.row(&document, "agent");
    assert_eq!(row["needs"][0]["name"], "auth", "{document}");
    let output = setup
        .command(&["needs", "--repo", "agent"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        needs_table(
            row["dir"].as_str().unwrap(),
            [
                "github.com/acme/agent",
                &row["needs"].to_string(),
                &row["provides"].to_string(),
            ]
        )
    );
}

#[test]
fn a_missing_directory_a_directory_outside_git_and_a_checkout_without_an_origin_each_fail_and_the_others_print()
 {
    let setup = Setup::new();
    setup.needs_case();
    let root = setup.root();
    write_text(&root.join("loose/mxv.toml"), NEEDS_HARNESS);
    fs::create_dir_all(root.join("plain")).unwrap();
    git(&root.join("plain"), &["init", "--quiet"]);
    setup.repository("local", &[("mxv.toml", NEEDS_DISPATCHER)]);
    setup.repository("filed", &[("mxv.toml", NEEDS_DISPATCHER)]);
    let filed = format!("file://{}", root.join("filed.git").display());
    setup.origin("filed", &filed);
    let (exit, document, stderr) = setup.json(&[
        "needs", "--repo", "missing", "--repo", "harness", "--repo", "loose", "--repo", "plain",
        "--repo", "local", "--repo", "filed",
    ]);
    assert_eq!(exit, 1, "{document}{stderr}");
    let rows = document["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{document}");
    setup.row(&document, "harness");
    let failures: Vec<(String, u64, String)> = document["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            (
                failure["key"].as_str().unwrap().to_owned(),
                failure["index"].as_u64().unwrap(),
                failure["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    // Each failure's key is the directory made absolute, as each row's
    // dir is.
    let key = |name: &str| root.join(name).display().to_string();
    assert_eq!(
        failures,
        [
            (key("missing"), 0, "mxv::needs::not_a_checkout".to_owned()),
            (key("loose"), 2, "mxv::needs::not_a_checkout".to_owned()),
            (key("plain"), 3, "mxv::needs::no_origin".to_owned()),
            (key("local"), 4, "mxv::needs::no_origin".to_owned()),
            (key("filed"), 5, "mxv::needs::no_origin".to_owned()),
        ],
        "{document}"
    );
    assert!(!document.to_string().contains("file://"), "{document}");
}

#[test]
fn an_invalid_starmap_file_fails_its_checkout_with_starmap_invalid() {
    let setup = Setup::new();
    setup.needs_case();
    setup.repository(
        "broken",
        &[
            ("mxv.toml", NEEDS_HARNESS),
            ("starmap.toml", "[variables.X]\nsource = 7\n"),
        ],
    );
    setup.origin("broken", "https://github.com/acme/broken");
    let (exit, document, stderr) =
        setup.json(&["needs", "--repo", "broken", "--repo", "dispatcher"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    setup.row(&document, "dispatcher");
    let failure = &document["failures"][0];
    assert_eq!(
        failure["key"],
        setup.root().join("broken").display().to_string(),
        "{document}"
    );
    assert_eq!(
        failure["code"], "mxv::manifest::starmap_invalid",
        "{document}"
    );
}

#[test]
fn no_user_name_and_no_password_of_an_origin_reach_the_output() {
    let setup = Setup::new();
    setup.needs_case();
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "harness"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let text = setup
        .command(&["needs", "--repo", "harness", "--long"])
        .output()
        .unwrap();
    let said = document.to_string()
        + &stderr
        + &String::from_utf8_lossy(&text.stdout)
        + &String::from_utf8_lossy(&text.stderr);
    assert!(said.contains("github.com/acme/harness"), "{said}");
    // The origin is https://someone:hunter2-token@github.com/acme/harness.git,
    // so each of these is printed if origin_key keeps the user part.
    for secret in ["hunter2-token", "someone"] {
        assert!(!said.contains(secret), "{secret} in {said}");
    }
}

/// A harness's starmap file whose secret's 1Password reference names a
/// vault and an item but no field, so the file does not parse at line 7.
const MALFORMED_HARNESS_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the harness signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-client" }
"#;

#[test]
fn a_malformed_secret_reference_fails_its_checkout_by_line_and_code_without_printing_it() {
    let setup = Setup::new();
    setup.repository(
        "harness",
        &[
            ("mxv.toml", NEEDS_HARNESS),
            ("starmap.toml", MALFORMED_HARNESS_SPEC),
        ],
    );
    setup.origin("harness", "https://github.com/acme/harness");
    let (exit, document, json_stderr) = setup.json(&["needs", "--repo", "harness"]);
    assert_eq!(exit, 1, "{document}{json_stderr}");
    let failure = &document["failures"][0];
    assert_eq!(
        failure["code"], "mxv::manifest::starmap_invalid",
        "{document}"
    );
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("line 7 (starmap::spec::bad_value)"),
        "{document}"
    );
    let text = setup
        .command(&["needs", "--repo", "harness"])
        .output()
        .unwrap();
    assert_eq!(text.status.code(), Some(1));
    let text_stdout = String::from_utf8_lossy(&text.stdout);
    let text_stderr = String::from_utf8_lossy(&text.stderr);
    assert!(
        text_stderr.contains("starmap::spec::bad_value"),
        "{text_stdout}{text_stderr}"
    );
    for (stream, said) in [
        ("--json stdout", document.to_string()),
        ("--json stderr", json_stderr.clone()),
        ("text stdout", text_stdout.into_owned()),
        ("text stderr", text_stderr.into_owned()),
    ] {
        for leaked in ["op://", "acme-staging/harness-client", "CLIENT_SECRET"] {
            assert!(!said.contains(leaked), "{leaked} in {stream}: {said}");
        }
    }
}

#[test]
fn a_starmap_file_of_a_process_in_the_checkout_s_top_is_named_without_a_dot() {
    let setup = Setup::new();
    setup.repository(
        "shelf",
        &[
            (
                "mxv.toml",
                &single("").replace("[processes.web]\n", "[processes.web]\ncwd = \".\"\n"),
            ),
            ("starmap.toml", "[variables.X]\nsource = 7\n"),
        ],
    );
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "shelf"]);
    assert_eq!(exit, 1, "{document}{stderr}");
    let failure = &document["failures"][0];
    assert_eq!(
        failure["code"], "mxv::manifest::starmap_invalid",
        "{document}"
    );
    assert_eq!(failure["fields"]["file"], "starmap.toml", "{document}");
    assert!(!document.to_string().contains("/./"), "{document}");
}

#[test]
fn a_need_whose_repo_is_a_path_on_this_machine_is_a_warning_and_not_a_need() {
    let setup = Setup::new();
    setup.repository(
        "shelf",
        &[(
            "mxv.toml",
            &single(
                "[needs.dispatcher-http]\nrepo = \"file:///srv/git/dispatcher.git\"\nfrom = \"http\"\n",
            ),
        )],
    );
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let row = setup.row(&document, "shelf");
    assert_eq!(row["needs"], serde_json::json!([]), "{document}");
    let warnings = row["warnings"].as_array().unwrap();
    let [warning] = warnings.as_slice() else {
        panic!("{document}");
    };
    assert_eq!(warning["code"], "mxv::needs::invalid", "{document}");
    assert_eq!(warning["line"], 5, "{document}");
    assert!(
        warning["message"]
            .as_str()
            .unwrap()
            .contains("`dispatcher-http`"),
        "{document}"
    );
    assert!(!document.to_string().contains("/srv/git"), "{document}");
}

/// Origins that name no hosted repository's origin key, each with a fake
/// token that no output may hold: a query, a fragment, a password with a
/// `/` or in an scp-like origin, a `:` in a path component, and schemes
/// other than ssh, git, http and https.
const UNKEYED_ORIGINS: [(&str, &str); 8] = [
    (
        "https://github.com/acme/harness.git?access_token=FAKETOKEN123",
        "FAKETOKEN123",
    ),
    (
        "https://github.com/acme/harness.git#FAKEFRAG111",
        "FAKEFRAG111",
    ),
    (
        "https://github.com/acme/dispatcher?private_token=FAKETOKEN789",
        "FAKETOKEN789",
    ),
    ("git:FAKEPASS456@github.com:acme/harness.git", "FAKEPASS456"),
    (
        "https://bob:ab/FAKESLASH@github.com/acme/harness.git",
        "FAKESLASH",
    ),
    (
        "https://github.com/acme/FAKECOLON:333/harness.git",
        "FAKECOLON",
    ),
    ("op://acme-vault/acme-item/field", "acme-item"),
    (
        "ftp://files.acme.example/acme/FAKEFTP/harness.git",
        "FAKEFTP",
    ),
];

impl Setup {
    /// Runs `mxv needs` with `args` in text and in `--json` mode, and
    /// returns the JSON document and everything that both runs printed on
    /// standard output and standard error.
    fn needs_said(&self, args: &[&str]) -> (Value, String) {
        let (_, document, json_stderr) = self.json(args);
        let text = self.command(args).output().unwrap();
        let said = document.to_string()
            + &json_stderr
            + &String::from_utf8_lossy(&text.stdout)
            + &String::from_utf8_lossy(&text.stderr);
        (document, said)
    }
}

#[test]
fn a_checkout_whose_origin_carries_a_query_a_credential_in_its_path_or_another_scheme_fails_with_no_origin_and_prints_no_token()
 {
    let setup = Setup::new();
    let mut args = vec!["needs".to_owned()];
    for (index, (url, _)) in UNKEYED_ORIGINS.iter().enumerate() {
        let name = format!("shelf-{index}");
        setup.repository(&name, &[("README.md", "Notes.\n")]);
        setup.origin(&name, url);
        args.extend(["--repo".to_owned(), name]);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (document, said) = setup.needs_said(&args);
    assert_eq!(document["data"], serde_json::json!([]), "{document}");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), UNKEYED_ORIGINS.len(), "{document}");
    for failure in failures {
        assert_eq!(failure["code"], "mxv::needs::no_origin", "{document}");
        let hint = failure["recovery"]["repair"].as_str().unwrap();
        assert!(hint.contains("remote set-url origin"), "{hint}");
        assert!(!hint.contains("remote add"), "{hint}");
    }
    for (url, token) in UNKEYED_ORIGINS {
        assert!(!said.contains(token), "{token} of {url} in {said}");
    }
}

#[test]
fn a_need_whose_repo_carries_a_query_a_credential_in_its_path_or_another_scheme_is_a_warning_that_names_only_the_need()
 {
    let setup = Setup::new();
    let needs: String = UNKEYED_ORIGINS
        .iter()
        .enumerate()
        .map(|(index, (url, _))| {
            format!("[needs.need-{index}]\nrepo = \"{url}\"\nfrom = \"http\"\n\n")
        })
        .collect();
    setup.repository("shelf", &[("mxv.toml", &single(&needs))]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (document, said) = setup.needs_said(&["needs", "--repo", "shelf"]);
    let row = setup.row(&document, "shelf");
    assert_eq!(row["needs"], serde_json::json!([]), "{document}");
    let warnings = row["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), UNKEYED_ORIGINS.len(), "{document}");
    for (index, warning) in warnings.iter().enumerate() {
        assert_eq!(warning["code"], "mxv::needs::invalid", "{document}");
        assert!(
            warning["message"]
                .as_str()
                .unwrap()
                .contains(&format!("`need-{index}`")),
            "{document}"
        );
    }
    assert!(said.contains("mxv::needs::invalid"), "{said}");
    for (url, token) in UNKEYED_ORIGINS {
        assert!(!said.contains(token), "{token} of {url} in {said}");
    }
}

#[test]
fn a_repo_whose_directory_holds_a_comma_is_read_as_one_directory() {
    let setup = Setup::new();
    setup.repository("shelf,notes", &[("README.md", "Notes.\n")]);
    setup.origin("shelf,notes", "https://github.com/acme/notes");
    let (exit, document, stderr) = setup.json(&["needs", "--repo", "shelf,notes"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let [row] = document["data"].as_array().unwrap().as_slice() else {
        panic!("{document}");
    };
    assert_eq!(row["origin"], "github.com/acme/notes", "{document}");
}

#[test]
fn needs_reads_the_current_checkout_when_no_repo_is_given() {
    let setup = Setup::new();
    setup.needs_case();
    let output = setup
        .command(&["needs", "--json"])
        .current_dir(setup.root().join("dispatcher"))
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0), "{document}");
    let [row] = document["data"].as_array().unwrap().as_slice() else {
        panic!("{document}");
    };
    assert_eq!(row["origin"], "github.com/acme/dispatcher", "{document}");
}

/// A harness's `mxv.toml` whose need misspells `repo` and whose provide
/// misspells `path`, each with a fake 1Password reference as the value, so
/// a test sees whether the refusal names the key and quotes no value.
const MISTYPED_TABLES: &str = r#"version = 1
ports = ["http"]

[processes.runner]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ports = { HARNESS_PORT = "http" }
listen = "http"

[needs.dispatcher-http]
repoo = "op://acme-vault/acme-item/SENTINEL31"
from = "http"

[needs.auth-api]
repo = "github.com/acme/auth"
from = "api"
frum = "op://acme-vault/acme-item/SENTINEL32"

[provides.runner-socket]
kind = "socket"
unit = "runner"
pathh = "op://acme-vault/acme-item/SENTINEL33"
"#;

/// Returns what `mxv needs` printed on its four streams, named, for the
/// arguments `args`: standard output and standard error of `--json` and of
/// the text mode.
fn streams(setup: &Setup, args: &[&str]) -> (i32, Value, Vec<(&'static str, String)>) {
    let (exit, document, json_stderr) = setup.json(args);
    let text = setup.command(args).output().unwrap();
    assert_eq!(text.status.code(), Some(exit), "{document}{json_stderr}");
    let said = vec![
        ("--json stdout", document.to_string()),
        ("--json stderr", json_stderr),
        (
            "text stdout",
            String::from_utf8_lossy(&text.stdout).into_owned(),
        ),
        (
            "text stderr",
            String::from_utf8_lossy(&text.stderr).into_owned(),
        ),
    ];
    (exit, document, said)
}

#[test]
fn a_misspelt_key_of_a_need_or_a_provide_is_a_warning_that_names_the_file_line_and_key_and_quotes_no_value()
 {
    let setup = Setup::new();
    setup.repository("harness", &[("mxv.toml", MISTYPED_TABLES)]);
    setup.origin("harness", "https://github.com/acme/harness");
    let (exit, document, said) = streams(&setup, &["needs", "--repo", "harness"]);
    assert_eq!(exit, 0, "{document}");
    let harness = setup.row(&document, "harness");
    assert_eq!(harness["needs"], serde_json::json!([]), "{document}");
    assert!(
        !harness["provides"]
            .as_array()
            .unwrap()
            .iter()
            .any(|provide| provide["kind"] == "socket"),
        "{document}"
    );
    let warnings: Vec<(String, String, u64, String)> = harness["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| {
            (
                warning["code"].as_str().unwrap().to_owned(),
                warning["file"].as_str().unwrap().to_owned(),
                warning["line"].as_u64().unwrap(),
                warning["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        warnings,
        [
            (
                "mxv::needs::invalid".to_owned(),
                "mxv.toml".to_owned(),
                9,
                "the need `dispatcher-http` holds the key repoo, and a need holds only repo or contract, and from".to_owned(),
            ),
            (
                "mxv::needs::invalid".to_owned(),
                "mxv.toml".to_owned(),
                13,
                "the need `auth-api` holds the key frum, and a need holds only repo or contract, and from".to_owned(),
            ),
            (
                "mxv::provides::invalid".to_owned(),
                "mxv.toml".to_owned(),
                18,
                "the provide `runner-socket` holds the key pathh, and a provide holds only kind, unit and path".to_owned(),
            ),
        ],
        "{document}"
    );
    let (_, text_stdout) = &said[2];
    assert!(
        text_stdout.contains("warning: \"mxv.toml\":9: mxv::needs::invalid: the need `dispatcher-http` holds the key repoo"),
        "{text_stdout}"
    );
    for (stream, text) in &said {
        for leaked in ["op://", "acme-vault", "SENTINEL3"] {
            assert!(!text.contains(leaked), "{leaked} in {stream}: {text}");
        }
    }
}

#[test]
fn a_mistyped_value_elsewhere_in_mxv_toml_fails_its_checkout_naming_the_file_and_key_and_quotes_no_value()
 {
    let setup = Setup::new();
    setup.needs_case();
    let manifest = format!(
        "{NEEDS_HARNESS}\n[secrets.op]\ncheck = \"op read op://acme-vault/acme-item/SENTINEL34\"\n"
    );
    setup.repository("broken", &[("mxv.toml", &manifest)]);
    setup.origin("broken", "https://github.com/acme/broken");
    let (exit, document, said) = streams(
        &setup,
        &["needs", "--repo", "broken", "--repo", "dispatcher"],
    );
    assert_eq!(exit, 1, "{document}");
    setup.row(&document, "dispatcher");
    let [failure] = document["failures"].as_array().unwrap().as_slice() else {
        panic!("{document}");
    };
    let broken = setup.root().join("broken");
    assert_eq!(failure["key"], broken.display().to_string(), "{document}");
    assert_eq!(failure["code"], "mxv::manifest::invalid", "{document}");
    let message = failure["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("\"{}\":17: ", broken.join("mxv.toml").display())),
        "{document}"
    );
    assert!(message.contains("`secrets.op.check`"), "{document}");
    assert!(
        said[3].1.contains("mxv::manifest::invalid"),
        "{}",
        said[3].1
    );
    for (stream, text) in &said {
        for leaked in ["op://", "acme-vault", "SENTINEL34", "op read"] {
            assert!(!text.contains(leaked), "{leaked} in {stream}: {text}");
        }
    }
}

#[test]
fn no_sign_in_no_check_reference_and_no_url_query_of_a_manifest_reach_the_output_or_a_failure() {
    let setup = Setup::new();
    let secret = "\n[secrets.op]\ncheck = [\"op\", \"read\", \"op://acme-vault/acme-item/SENTINEL41\"]\nsign_in = \"op signin --account SENTINEL42\"\n";
    setup.repository(
        "signed",
        &[("mxv.toml", &format!("{NEEDS_HARNESS}{secret}"))],
    );
    setup.origin("signed", "https://github.com/acme/signed");
    let mistyped =
        "\n[secrets.op]\ncheck = [\"true\"]\nsign_in = [\"op signin --account SENTINEL43\"]\n";
    setup.repository(
        "unsigned",
        &[("mxv.toml", &format!("{NEEDS_HARNESS}{mistyped}"))],
    );
    setup.origin("unsigned", "https://github.com/acme/unsigned");
    let deployed = "\n[deployed.auth]\nurl = \"https://auth.acme.example/?token=SENTINEL44\"\n";
    setup.repository(
        "deployed",
        &[("mxv.toml", &format!("{NEEDS_HARNESS}{deployed}"))],
    );
    setup.origin("deployed", "https://github.com/acme/deployed");
    let (exit, document, said) = streams(
        &setup,
        &[
            "needs", "--repo", "signed", "--repo", "unsigned", "--repo", "deployed",
        ],
    );
    assert_eq!(exit, 1, "{document}");
    let signed = setup.row(&document, "signed");
    assert_eq!(signed["needs"][0]["name"], "dispatcher-http", "{document}");
    let codes: Vec<&str> = document["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["mxv::manifest::invalid", "mxv::manifest::invalid"],
        "{document}"
    );
    let messages: Vec<&str> = document["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["message"].as_str().unwrap())
        .collect();
    assert!(messages[0].contains("`secrets.op.sign_in`"), "{document}");
    assert!(messages[1].contains("query"), "{document}");
    for (stream, text) in &said {
        for leaked in [
            "SENTINEL4",
            "op://",
            "acme-vault",
            "op signin",
            "token=",
            "auth.acme.example",
        ] {
            assert!(!text.contains(leaked), "{leaked} in {stream}: {text}");
        }
    }
}

#[test]
fn the_document_of_needs_matches_its_committed_schema() {
    let setup = Setup::new();
    setup.needs_case();
    let (_, document, stderr) = setup.json(&[
        "needs",
        "--repo",
        "harness",
        "--repo",
        "dispatcher",
        "--repo",
        "missing",
    ]);
    let schema: Value = serde_json::from_str(include_str!("golden/schemas/mxv-needs-v1.json"))
        .unwrap_or_else(|error| panic!("the committed schema does not parse: {error}"));
    if let Err(error) = conforms(&schema, &schema, &document, "$") {
        panic!("{error}: {document}{stderr}");
    }
}

/// Checks `value` at `path` against `schema`, with each `$ref` resolved in
/// the `$defs` of `root`. It handles the keywords of the schemas that
/// crumbkit writes, and fails on any other, so no keyword passes
/// unchecked.
fn conforms(root: &Value, schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return if schema == &Value::Bool(true) {
            Ok(())
        } else {
            Err(format!("{path}: the schema admits nothing"))
        };
    };
    for (keyword, rule) in object {
        match keyword.as_str() {
            "$ref" => {
                let name = rule.as_str().unwrap().trim_start_matches("#/$defs/");
                conforms(root, &root["$defs"][name], value, path)?;
            }
            "type" => {
                let names: Vec<&str> = match (rule.as_str(), rule.as_array()) {
                    (Some(name), _) => vec![name],
                    (None, Some(names)) => names.iter().filter_map(Value::as_str).collect(),
                    (None, None) => return Err(format!("{path}: type {rule}")),
                };
                let fits = names.iter().any(|name| match *name {
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "integer" => value.is_u64() || value.is_i64(),
                    "number" => value.is_number(),
                    "boolean" => value.is_boolean(),
                    "null" => value.is_null(),
                    _ => false,
                });
                if !fits {
                    return Err(format!("{path}: {value} is not of type {rule}"));
                }
            }
            "const" if value != rule => return Err(format!("{path}: {value} is not {rule}")),
            "enum" if !rule.as_array().unwrap().contains(value) => {
                return Err(format!("{path}: {value} is not in {rule}"));
            }
            "required" => {
                for name in rule.as_array().unwrap() {
                    if value.is_object() && value.get(name.as_str().unwrap()).is_none() {
                        return Err(format!("{path}: no {name}"));
                    }
                }
            }
            "properties" | "additionalProperties" => {
                let Value::Object(fields) = value else {
                    continue;
                };
                let properties = object.get("properties");
                for (name, field) in fields {
                    let declared = properties.and_then(|properties| properties.get(name));
                    let applies = match (keyword.as_str(), declared) {
                        ("properties", Some(property)) => Some(property),
                        ("additionalProperties", None) => Some(rule),
                        _ => None,
                    };
                    if let Some(property) = applies {
                        conforms(root, property, field, &format!("{path}.{name}"))?;
                    }
                }
            }
            "propertyNames" => {
                if let Value::Object(fields) = value {
                    for name in fields.keys() {
                        conforms(
                            root,
                            rule,
                            &Value::String(name.clone()),
                            &format!("{path}.{name}"),
                        )?;
                    }
                }
            }
            "items" => {
                if let Value::Array(items) = value {
                    for (index, item) in items.iter().enumerate() {
                        conforms(root, rule, item, &format!("{path}[{index}]"))?;
                    }
                }
            }
            "anyOf" | "oneOf" => {
                let fits = rule
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|member| conforms(root, member, value, path).is_ok())
                    .count();
                if fits == 0 || (keyword == "oneOf" && fits > 1) {
                    return Err(format!("{path}: {value} fits {fits} members of {keyword}"));
                }
            }
            "allOf" => {
                for member in rule.as_array().unwrap() {
                    conforms(root, member, value, path)?;
                }
            }
            "minimum" => {
                if value.as_f64().unwrap_or(0.0) < rule.as_f64().unwrap() {
                    return Err(format!("{path}: {value} is below {rule}"));
                }
            }
            // The test has no regular expression engine, so it checks only
            // that a value under `pattern` is a string; the tests above
            // check each code that the document holds.
            "pattern" if !value.is_string() => {
                return Err(format!("{path}: {value} is not a string"));
            }
            "const" | "enum" | "title" | "description" | "format" | "$schema" | "$defs" | "$id"
            | "$anchor" | "pattern" => {}
            other => return Err(format!("{path}: the keyword {other} is not handled")),
        }
    }
    Ok(())
}

/// A harness's `mxv.toml` with a fake secret in the places where a parser
/// could echo the file's own text: the name of a need, a key of a need,
/// the name and a key of a provide, a provide's path, and an entry of
/// `[needs]` that is not a table.
const SENTINEL_NAMES: &str = r#"version = 1

[processes.runner]
argv = ["sh", "-c", "echo ready; exec sleep 60"]

[needs."op://acme-vault/acme-item/SENTINEL51"]
from = "http"

[needs.auth-api]
repo = "github.com/acme/auth"
from = "api"
"op://acme-vault/acme-item/SENTINEL52" = 1

[provides."https://u:SENTINEL53@h.example/x"]
kind = "pipe"

[provides.runner-socket]
kind = "socket"
unit = "runner"
path = "run/runner.sock"
"sign_in SENTINEL54" = 1

[provides.runner-api]
kind = "socket"
unit = "runner"
path = "https://deploy:SENTINEL55@api.example.com/v1?access_token=SENTINEL56"

[provides.runner-vault]
kind = "socket"
unit = "runner"
path = "op://acme-vault/acme-item/SENTINEL57"
"#;

#[test]
fn a_name_a_key_or_a_provide_path_that_is_not_plain_is_a_warning_on_its_line_that_quotes_none_of_it()
 {
    let setup = Setup::new();
    let manifest = format!("{SENTINEL_NAMES}\n[needs.more]\n\"ghp_SENTINEL58\" = \"x\"\n");
    setup.repository("harness", &[("mxv.toml", &manifest)]);
    setup.origin("harness", "https://github.com/acme/harness");
    let (exit, document, said) = streams(&setup, &["needs", "--repo", "harness"]);
    assert_eq!(exit, 0, "{document}");
    let harness = setup.row(&document, "harness");
    assert_eq!(harness["needs"], serde_json::json!([]), "{document}");
    assert!(
        !harness["provides"]
            .as_array()
            .unwrap()
            .iter()
            .any(|provide| provide["kind"] == "socket"),
        "{document}"
    );
    let lines: Vec<u64> = harness["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| warning["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [6, 9, 14, 17, 23, 28, 33], "{document}");
    for (stream, text) in &said {
        for leaked in ["SENTINEL5", "op://", "acme-vault", "h.example", "sign_in"] {
            assert!(!text.contains(leaked), "{leaked} in {stream}: {text}");
        }
    }
}

#[test]
fn a_manifest_key_that_is_not_plain_fails_its_checkout_by_line_and_quotes_none_of_it() {
    let setup = Setup::new();
    setup.needs_case();
    let unknown = format!("\"op://acme-vault/acme-item/SENTINEL61\" = 1\n{NEEDS_HARNESS}");
    setup.repository("unknown", &[("mxv.toml", &unknown)]);
    setup.origin("unknown", "https://github.com/acme/unknown");
    let missing = format!(
        "{NEEDS_HARNESS}\n[processes.\"op://acme-vault/acme-item/SENTINEL62\"]\ncwd = \".\"\n"
    );
    setup.repository("missing", &[("mxv.toml", &missing)]);
    setup.origin("missing", "https://github.com/acme/missing");
    let (exit, document, said) = streams(
        &setup,
        &[
            "needs",
            "--repo",
            "unknown",
            "--repo",
            "missing",
            "--repo",
            "dispatcher",
        ],
    );
    assert_eq!(exit, 1, "{document}");
    setup.row(&document, "dispatcher");
    let codes: Vec<&str> = document["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["mxv::manifest::unknown_key", "mxv::manifest::invalid"],
        "{document}"
    );
    assert_eq!(document["failures"][0]["fields"]["line"], 1, "{document}");
    for (stream, text) in &said {
        for leaked in ["SENTINEL6", "op://", "acme-vault"] {
            assert!(!text.contains(leaked), "{leaked} in {stream}: {text}");
        }
    }
}

#[test]
fn a_misspelt_top_level_table_and_a_checkout_s_own_deployed_table_are_warnings_of_needs() {
    let setup = Setup::new();
    let manifest = single(
        "[need.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n\n[deployed.auth]\nurl = \"https://auth.acme.example\"\n",
    );
    setup.repository("shelf", &[("mxv.toml", &manifest)]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, said) = streams(&setup, &["needs", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");
    let row = setup.row(&document, "shelf");
    assert_eq!(row["needs"], serde_json::json!([]), "{document}");
    let warnings: Vec<(String, u64)> = row["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|warning| {
            (
                warning["code"].as_str().unwrap().to_owned(),
                warning["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        warnings,
        [
            ("mxv::manifest::ignored_table".to_owned(), 5),
            ("mxv::deployed::ignored".to_owned(), 9),
        ],
        "{document}"
    );
    assert!(
        row["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("`[need]`"),
        "{document}"
    );
    let (_, text_stdout) = &said[2];
    assert!(
        text_stdout.contains("warning: \"mxv.toml\":5: mxv::manifest::ignored_table"),
        "{text_stdout}"
    );
    for (_, text) in &said {
        assert!(!text.contains("auth.acme.example"), "{text}");
    }
}

#[test]
fn a_workspace_table_that_new_from_refuses_warns_as_up_does() {
    let setup = Setup::new();
    let manifest = single("[workspace]\nrepo = [\"github.com/acme/auth\"]\n");
    setup.repository("shelf", &[("mxv.toml", &manifest)]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, said) = streams(&setup, &["needs", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");
    let row = setup.row(&document, "shelf");
    let [warning] = &row["warnings"].as_array().unwrap()[..] else {
        panic!("{document}");
    };
    assert_eq!(warning["code"], "mxv::manifest::workspace_table");
    let message = "the manifest has the unknown key `repo`; only `mxv new --from` reads `[workspace]`, and it refuses this table";
    assert_eq!(warning["message"], message);
    let (_, text_stdout) = &said[2];
    let line = format!(
        "warning: \"mxv.toml\":{}: mxv::manifest::workspace_table: {message}",
        warning["line"]
    );
    assert!(text_stdout.contains(&line), "{text_stdout}");
}

#[test]
fn a_checkout_with_no_origin_is_told_to_add_one_and_one_with_a_refused_origin_to_change_it() {
    let setup = Setup::new();
    setup.repository("bare-shelf", &[("README.md", "Notes.\n")]);
    git(
        &setup.root().join("bare-shelf"),
        &["remote", "remove", "origin"],
    );
    setup.repository("query-shelf", &[("README.md", "Notes.\n")]);
    setup.origin(
        "query-shelf",
        "https://example.invalid/acme/app?token=FAKEQ1",
    );
    let (document, said) =
        setup.needs_said(&["needs", "--repo", "bare-shelf", "--repo", "query-shelf"]);
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 2, "{document}");
    let hints: Vec<&str> = failures
        .iter()
        .map(|failure| failure["recovery"]["repair"].as_str().unwrap())
        .collect();
    assert!(
        hints.iter().any(|hint| hint.contains("remote add origin")),
        "{document}"
    );
    assert!(
        hints.iter().any(
            |hint| hint.contains("remote set-url origin") && hint.contains("without the query")
        ),
        "{document}"
    );
    assert!(!said.contains("FAKEQ1"), "{said}");
}

#[test]
fn a_checkout_whose_origin_has_a_refused_host_is_told_why() {
    let setup = Setup::new();
    setup.repository("shelf", &[("README.md", "Notes.\n")]);
    setup.origin("shelf", "https://gitea.b\u{fc}cher.example/acme/app");
    let (document, said) = setup.needs_said(&["needs", "--repo", "shelf"]);
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    assert_eq!(failures[0]["code"], "mxv::needs::no_origin", "{document}");
    assert_eq!(
        failures[0]["message"],
        format!(
            "the origin of the checkout \"{}\" is a URL whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone, so mxv cannot give its origin key",
            setup.root().join("shelf").display()
        ),
        "{document}"
    );
    assert!(!said.contains("names a hosted repository"), "{said}");
    assert!(!said.contains('\u{fc}'), "{said}");
}
