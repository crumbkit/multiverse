//! The JSON Schemas of the files that people and agents write, `mxv.toml`
//! and `config.toml`: files written from them alone run, and mxv's own
//! documents hold no file that they refuse.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the documents of the repository and write files for mxv to read"
)]

use std::fs;
use std::path::Path;

use multiverse::{Manifest, ManifestProblem};
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

const CONFIG: &str = "mxv/config/v1";
const MANIFEST: &str = "mxv/manifest/v1";

/// A manifest that was written from the printed schema alone.
const WRITTEN_MANIFEST: &str = r#"
version = 1
ports = ["web", "cache"]
routes = ["web"]
disposable = ["web/test-results/"]
clone_on_new = ["web/.yarn/"]

[processes.migrate]
argv = ["./bin/migrate"]
needs = ["db"]
oneshot = true

[processes.web]
argv = ["npm", "run", "dev"]
build = ["npm", "run", "build"]
cwd = "web"
env = { CACHE_URL = "redis://127.0.0.1:{port.cache}" }
ports = { PORT = "web" }
listen = "web"
ready = { timeout_seconds = 120 }
depends_on = ["migrate", "cache"]
needs = ["db", "store"]
hosts = ["local.app.example.com"]

[processes.web.permissions]
write = ["$STATE", "web/dist"]
listen = ["web"]
connect = ["migrate", "cache"]

[containers.cache]
image = "redis:7.4"
ports = { 6379 = "cache" }
volumes = { data = "/data" }
owner = "999:999"

[service.db]
kind = "postgres"
createdb = true
extensions = ["vector"]
collation = "en_US.UTF-8"
env = { DATABASE_URL = "{url}" }

[service.store]
kind = "dynamodb"
env = { INBOX_TABLE = "{table.inbox}" }

[service.store.tables.inbox]
hash = "pk:S"
range = "sk:S"
indexes.by-owner = { hash = "owner:S" }

[tasks.test]
argv = ["npm", "test"]
dir = "web"
needs = ["db"]

[secrets.aws]
check = ["aws", "sts", "get-caller-identity"]
sign_in = "aws sso login"

[secrets.GH_TOKEN]
source = "github-login"

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"

[provides.web-socket]
kind = "socket"
unit = "web"
path = "run/web.sock"
"#;

/// A config file that was written from the printed schema alone.
const WRITTEN_CONFIG: &str = r#"
root = "~/work"
ports_range = [21000, 21999]
disposable = ["coverage/"]
clone_on_new = ["node_modules/", ".venv/"]
clean_idle = "3d"
max_disposable = "50GiB"
archive_idle = "0"
retain = "10d"
stop_idle = "90m"
archive_max_file = "1GB"
proxy_http = "127.0.0.1:8080"
proxy_https = "[::1]:8443"
caddy = "~/bin/caddy"
"#;

/// Returns `mxv` with its directories in `home`.
fn mxv(home: &Path) -> Command {
    Command::new(cargo_bin!("mxv"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
}

/// Returns the exit code and the document of `command` with `--json`.
fn json(command: Command) -> (i32, Value) {
    let output = command.arg("--json").output().unwrap();
    let document = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {output:?}"));
    (output.status.code().unwrap(), document)
}

/// Returns the schema `id` as `mxv schemas show` prints it.
fn printed(id: &str) -> Value {
    let home = tempfile::tempdir().unwrap();
    let (exit, mut document) = json(mxv(home.path()).args(["schemas", "show", id]));
    assert_eq!(exit, 0, "{document}");
    document["data"][0]["schema"].take()
}

/// Returns each fault that `schema` finds in the TOML file `text`.
fn faults(schema: &Value, text: &str) -> Vec<String> {
    let file: toml::Table = toml::from_str(text).unwrap();
    jsonschema::validator_for(schema)
        .unwrap()
        .iter_errors(&serde_json::to_value(file).unwrap())
        .map(|fault| format!("{}: {fault}", fault.instance_path()))
        .collect()
}

/// Writes `text` as the config file of `home`.
fn config(home: &Path, text: &str) {
    let dir = home.join(".config/mxv");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.toml"), text).unwrap();
}

#[test]
fn mxv_lists_both_files_with_the_kind_file() {
    let home = tempfile::tempdir().unwrap();
    let (exit, document) = json(mxv(home.path()).args(["schemas", "list", "--all"]));
    assert_eq!(exit, 0, "{document}");
    let files: Vec<&str> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "file")
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(files, [CONFIG, MANIFEST]);
}

#[test]
fn a_manifest_written_from_the_schema_alone_loads() {
    assert_eq!(faults(&printed(MANIFEST), WRITTEN_MANIFEST), [""; 0]);
    let manifest = Manifest::parse(WRITTEN_MANIFEST, Path::new("/repo/mxv.toml")).unwrap();
    assert_eq!(manifest.warnings, [""; 0]);
    assert_eq!(manifest.processes.len(), 2);
    assert_eq!(manifest.secret_sources.len(), 1);
}

#[test]
fn a_config_file_written_from_the_schema_alone_loads() {
    assert_eq!(faults(&printed(CONFIG), WRITTEN_CONFIG), [""; 0]);
    let home = tempfile::tempdir().unwrap();
    config(home.path(), WRITTEN_CONFIG);
    let (exit, document) = json(mxv(home.path()).args(["clean", "--all", "--dry-run"]));
    assert_eq!(exit, 0, "{document}");
    // The command reads the file: one with an unknown key stops it.
    config(home.path(), "roots = 1\n");
    let (exit, document) = json(mxv(home.path()).args(["clean", "--all", "--dry-run"]));
    assert_eq!(exit, 1, "{document}");
}

#[test]
fn an_unknown_setting_gives_the_schema_as_a_step_that_runs_while_the_file_is_refused() {
    let home = tempfile::tempdir().unwrap();
    config(home.path(), "roots = \"/srv\"\n");
    let (exit, document) = json(mxv(home.path()).args(["clean", "--all", "--dry-run"]));
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::config::invalid");
    let output = mxv(home.path())
        .args(["clean", "--all", "--dry-run"])
        .output()
        .unwrap();
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(told.contains("mxv schemas show mxv/config/v1"), "{told}");

    let (exit, shown) = json(mxv(home.path()).args(["schemas", "show", CONFIG]));
    assert_eq!(exit, 0, "{shown}");

    // A value that a setting refuses is no question of keys.
    config(home.path(), "root = \"work\"\n");
    let output = mxv(home.path())
        .args(["clean", "--all", "--dry-run"])
        .output()
        .unwrap();
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(
        told.contains("relative path") && !told.contains("schemas"),
        "{told}"
    );
}

/// Returns the text of each `toml` block of the Markdown file `text`.
fn blocks(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut open: Option<String> = None;
    for line in text.lines() {
        match &mut open {
            None if line.trim() == "```toml" => open = Some(String::new()),
            None => {}
            Some(_) if line.trim() == "```" => found.extend(open.take()),
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
        }
    }
    found
}

#[test]
fn the_schemas_agree_with_mxv_about_each_toml_file_of_the_documents() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = printed(MANIFEST);
    let settings = printed(CONFIG);
    let mut read = vec![(
        "mxv.toml",
        fs::read_to_string(root.join("mxv.toml")).unwrap(),
    )];
    for name in ["crates/mxv/README.md", "crates/phase/docs/design.md"] {
        let text = fs::read_to_string(root.join(name)).unwrap();
        read.extend(blocks(&text).into_iter().map(|block| (name, block)));
    }
    let (mut accepted, mut configs) = (0, 0);
    for (name, text) in &read {
        if text.starts_with("root = ") {
            assert_eq!(faults(&settings, text), [""; 0], "{name}:\n{text}");
            configs += 1;
            continue;
        }
        match Manifest::parse(text, Path::new("/repo/mxv.toml")) {
            Ok(_) => {
                assert_eq!(faults(&schema, text), [""; 0], "{name}:\n{text}");
                accepted += 1;
            }
            Err(error) if matches!(error.problem, ManifestProblem::UnknownKey { .. }) => {
                assert!(!faults(&schema, text).is_empty(), "{name}:\n{text}");
            }
            // A block can show a part of a file, whose names it leaves out.
            Err(_) => {}
        }
    }
    assert!(accepted >= 10 && configs == 1, "{accepted}, {configs}");
}
