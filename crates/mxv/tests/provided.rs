//! End-to-end tests of the provided variables of a process's starmap
//! file. Each test builds two repositories, `catalogue` and `shelf`, each
//! with a bare origin of its own, in a temporary directory, and runs the
//! built `mxv` binary with its own state directory and workspace root
//! there. The catalogue's process `api` listens on its port `http`, and the
//! shelf's `starmap.toml` binds variables to that port.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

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

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};
use crate::test_ports::PortBlock;

/// The longest that a test lets one `mxv` command run.
const MOST_WAIT: Duration = Duration::from_secs(60);

/// The catalogue's manifest: `api` listens on `http` and is ready once it
/// prints `ready`.
const CATALOGUE: &str = "ports = [\"http\"]\n\n[processes.api]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = { PORT = \"http\" }\nlisten = \"http\"\nready = { log = \"^ready$\" }\n";

/// The shelf's manifest: `web` writes its environment to `seen.txt` and is
/// ready once it prints `ready`, and the task `check` exits 0.
const SHELF: &str = "[processes.web]\nargv = [\"sh\", \"-c\", \"env > seen.txt; echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\n\n[tasks.check]\nargv = [\"true\"]\n";

/// A temporary directory with the repositories `catalogue` and `shelf`, a
/// workspace root, a state directory and a block of host ports.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The host ports that `mxv up` allocates from.
    ports: PortBlock,
    /// The workspaces other than `triage` that the test created, which
    /// the setup takes down when it drops.
    others: std::cell::RefCell<Vec<String>>,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let setup = Self {
            dir,
            ports: PortBlock::claim(),
            others: std::cell::RefCell::default(),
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
            .timeout(MOST_WAIT)
    }

    /// Runs `mxv` with `args`, and returns the exit code and standard
    /// error.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let output = self.command(args).output().unwrap();
        (
            exit_code(args, &output),
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let exit = exit_code(args, &output);
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (exit, document)
    }

    /// Creates the workspace `triage` with a checkout of `catalogue` and
    /// one of `shelf`, whose `starmap.toml` holds `spec`, and returns the
    /// workspace's directory.
    fn workspace(&self, spec: &str) -> PathBuf {
        self.repository("catalogue", &[("mxv.toml", CATALOGUE)]);
        self.repository("shelf", &[("mxv.toml", SHELF), ("starmap.toml", spec)]);
        let (exit, document) =
            self.json(&["new", "triage", "--repo", "catalogue", "--repo", "shelf"]);
        assert_eq!(exit, 0, "{document}");
        self.root().join("workspaces/triage")
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.json(&["down", "-w", "triage"]);
        for name in self.others.borrow().iter() {
            let _ = self.json(&["down", "-w", name]);
        }
    }
}

/// Returns the exit code of the run of `mxv` with `args`, or panics with
/// what it printed when a signal ended it, as [`MOST_WAIT`] does.
fn exit_code(args: &[&str], output: &std::process::Output) -> i32 {
    output.status.code().unwrap_or_else(|| {
        panic!(
            "`mxv {}` ended without an exit code ({}); a test stops a run that takes longer \
             than {MOST_WAIT:?}. It printed: {}{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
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

/// Returns a starmap file entry that declares the required variable `name`
/// as provided with `bind`.
fn provided(name: &str, bind: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A value of the catalogue.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {bind}\n\n"
    )
}

/// Returns the variables of the environment that a process wrote to
/// `file`. The process writes the file before it prints the line that
/// makes it ready, so the file is complete once `mxv up` returns.
fn seen(file: &Path) -> Vec<(String, String)> {
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[test]
fn up_gives_a_process_the_url_and_port_of_another_checkouts_unit_that_its_starmap_file_binds() {
    let setup = Setup::new();
    let spec = provided(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
    ) + &provided(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/api" }"#,
    );
    let workspace = setup.workspace(&spec);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, shown) = setup.json(&["show", "triage"]);
    assert_eq!(exit, 0, "{shown}");
    let port = shown["data"][0]["ports"]["catalogue-http"]
        .as_u64()
        .unwrap_or_else(|| panic!("no port catalogue-http: {shown}"));
    let vars = seen(&workspace.join("shelf/seen.txt"));
    let value = |name: &str| {
        vars.iter()
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| panic!("no {name}: {vars:?}"))
    };
    assert_eq!(value("CATALOGUE_PORT"), port.to_string());
    assert_eq!(value("CATALOGUE_URL"), format!("http://127.0.0.1:{port}"));
}

#[test]
fn up_refuses_a_bind_to_a_unit_that_does_not_exist_before_any_process_starts() {
    let setup = Setup::new();
    let workspace = setup.workspace(&provided(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/search" }"#,
    ));
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    assert_eq!(document["fields"]["unit"], "shelf-web", "{document}");
    assert_eq!(
        document["fields"]["variable"], "CATALOGUE_URL",
        "{document}"
    );
    assert_eq!(document["fields"]["app"], "catalogue/search", "{document}");
    assert_eq!(document["fields"]["port"], "listen", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("\"catalogue/search\""), "{document}");
    assert!(
        message.contains("the listen port of \"catalogue/search\""),
        "{document}"
    );
    assert!(!workspace.join("shelf/seen.txt").exists());
}

#[test]
fn up_refuses_a_bind_to_a_port_that_the_unit_does_not_have_and_names_both() {
    let setup = Setup::new();
    setup.workspace(&provided(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", port = "grpc" }"#,
    ));
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    assert_eq!(document["fields"]["app"], "catalogue/api", "{document}");
    assert_eq!(document["fields"]["port"], "grpc", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("\"catalogue/api\""), "{document}");
    assert!(message.contains("\"grpc\""), "{document}");
}

#[test]
fn up_refuses_a_starmap_file_that_does_not_parse() {
    let setup = Setup::new();
    setup.workspace("[variables.BROKEN]\npurpose = 3\n");
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::starmap_invalid",
        "{document}"
    );
    assert_eq!(document["fields"]["file"], "starmap.toml", "{document}");
}

/// Returns the starmap file that binds `CATALOGUE_URL` and
/// `CATALOGUE_PORT` to the catalogue's api.
fn both_binds() -> String {
    provided(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
    ) + &provided(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/api" }"#,
    )
}

#[test]
fn restart_gives_the_process_its_provided_variables_again() {
    let setup = Setup::new();
    let workspace = setup.workspace(&both_binds());
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let (_, shown) = setup.json(&["show", "triage"]);
    let port = shown["data"][0]["ports"]["catalogue-http"]
        .as_u64()
        .unwrap();
    let file = workspace.join("shelf/seen.txt");
    fs::remove_file(&file).unwrap();
    let (exit, document) = setup.json(&["restart", "-w", "triage", "shelf-web"]);
    assert_eq!(exit, 0, "{document}");
    let vars = seen(&file);
    assert!(
        vars.contains(&("CATALOGUE_PORT".to_owned(), port.to_string())),
        "{vars:?}"
    );
}

#[test]
fn a_second_up_restarts_nothing_while_the_proxy_serves_the_provided_url() {
    let setup = Setup::new();
    let config = setup.root().join("config/mxv/config.toml");
    // No test binds port 80 or 443, and a missing Caddy leaves the URLs as
    // they are.
    let [http, https] = [(); 2]
        .map(|()| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap())
        .map(|held| held.local_addr().unwrap().port());
    let lines = format!(
        "caddy = \"/nonexistent/caddy\"\nproxy_http = \"127.0.0.1:{http}\"\nproxy_https = \"127.0.0.1:{https}\"\n"
    );
    write_text(&config, &(setup.ports.config_line() + &lines));
    let catalogue = CATALOGUE.replacen("\n", "\nroutes = [\"http\"]\n", 1);
    setup.repository("catalogue", &[("mxv.toml", &catalogue)]);
    setup.repository(
        "shelf",
        &[("mxv.toml", SHELF), ("starmap.toml", &both_binds())],
    );
    let (exit, document) = setup.json(&["new", "triage", "--repo", "catalogue", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");

    let (exit, first) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    let (exit, second) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{second}");

    let vars = seen(&setup.root().join("workspaces/triage/shelf/seen.txt"));
    assert!(
        vars.iter()
            .any(|(name, value)| name == "CATALOGUE_URL" && value.starts_with("https://")),
        "{vars:?}"
    );
    let pids = |document: &Value| -> Vec<Value> {
        let rows = document["data"].as_array().unwrap();
        rows.iter().map(|row| row["pid"].clone()).collect()
    };
    assert_eq!(pids(&first).len(), 2, "{first}");
    assert_eq!(pids(&first), pids(&second), "{second}");
}

#[test]
fn run_of_a_task_succeeds_when_every_bind_names_a_port_of_the_workspace() {
    let setup = Setup::new();
    setup.workspace(&both_binds());
    let (exit, stderr) = setup.text(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 0, "{stderr}");
}

#[test]
fn run_of_a_task_leaves_out_the_process_of_a_bind_to_a_unit_that_does_not_exist() {
    let setup = Setup::new();
    setup.workspace(&provided(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/search" }"#,
    ));
    let (exit, stderr) = setup.text(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(
        stderr.contains("info: shelf-web: left out of this command, because its variables cannot be resolved; `mxv up shelf-web` says why\n"),
        "{stderr}"
    );
}

/// Returns the manifest of a neighbour whose process `unit` listens on
/// `http`, writes its environment to `seen.txt` and is ready once it
/// prints `ready`. Its task `check` prints `checked` on standard error.
fn neighbour(unit: &str) -> String {
    format!(
        "ports = [\"http\"]\n\n[processes.{unit}]\nargv = [\"sh\", \"-c\", \"env > seen.txt; echo ready; exec sleep 60\"]\nports = {{ PORT = \"http\" }}\nlisten = \"http\"\nready = {{ log = \"^ready$\" }}\n\n[tasks.check]\nargv = [\"sh\", \"-c\", \"echo checked >&2\"]\n"
    )
}

/// The three neighbours, each with its checkout, its process and the
/// variable that the other two bind to its URL.
const NEIGHBOURS: [(&str, &str, &str); 3] = [
    ("catalogue", "api", "CATALOGUE_URL"),
    ("shelf", "web", "SHELF_URL"),
    ("ledger", "book", "LEDGER_URL"),
];

/// Returns a starmap file entry that declares the optional variable `name`
/// as provided with `bind`.
fn optional(name: &str, bind: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A value of a neighbour.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {bind}\n\n"
    )
}

/// Returns the starmap file of the neighbour `own`, which binds an
/// optional variable to the URL of each other neighbour, and names
/// `shelf_unit` in place of the catalogue's `api` when `own` is `shelf`.
fn neighbour_spec(own: &str, shelf_unit: &str) -> String {
    NEIGHBOURS
        .iter()
        .filter(|(checkout, _, _)| *checkout != own)
        .map(|(checkout, unit, variable)| {
            let unit = if own == "shelf" && *checkout == "catalogue" {
                shelf_unit
            } else {
                unit
            };
            optional(
                variable,
                &format!(r#"{{ provided = "multiverse/url", app = "{checkout}/{unit}" }}"#),
            )
        })
        .collect()
}

impl Setup {
    /// Makes the three neighbours' repositories, where the shelf binds
    /// `CATALOGUE_URL` to `catalogue/<shelf_unit>`.
    fn neighbours(&self, shelf_unit: &str) {
        for (checkout, unit, _) in NEIGHBOURS {
            let spec = neighbour_spec(checkout, shelf_unit);
            self.repository(
                checkout,
                &[("mxv.toml", &neighbour(unit)), ("starmap.toml", &spec)],
            );
        }
    }

    /// Creates the workspace `name` with a checkout of each of `checkouts`,
    /// and returns its directory.
    fn workspace_of(&self, name: &str, checkouts: &[&str]) -> PathBuf {
        let mut args = vec!["new", name];
        for checkout in checkouts {
            args.extend(["--repo", checkout]);
        }
        let (exit, document) = self.json(&args);
        assert_eq!(exit, 0, "{document}");
        if name != "triage" {
            self.others.borrow_mut().push(name.to_owned());
        }
        self.root().join("workspaces").join(name)
    }
}

/// Returns the names of the neighbours' variables that the environment in
/// `file` holds.
fn neighbour_variables(file: &Path) -> Vec<String> {
    let vars = seen(file);
    NEIGHBOURS
        .iter()
        .map(|(_, _, variable)| *variable)
        .filter(|variable| vars.iter().any(|(name, _)| name == variable))
        .map(str::to_owned)
        .collect()
}

#[test]
fn up_leaves_an_optional_bind_to_a_missing_checkout_unset_and_starts_every_process() {
    let setup = Setup::new();
    setup.neighbours("api");
    let cases: [(&str, &[&str]); 3] = [
        ("solo", &["shelf"]),
        ("pair", &["shelf", "catalogue"]),
        ("trio", &["shelf", "catalogue", "ledger"]),
    ];
    for (name, checkouts) in cases {
        let workspace = setup.workspace_of(name, checkouts);
        let (exit, document) = setup.json(&["up", "-w", name]);
        assert_eq!(exit, 0, "{name}: {document}");
        let rows = document["data"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: no rows: {document}"));
        assert_eq!(rows.len(), checkouts.len(), "{name}: {document}");
        for (checkout, _, own) in NEIGHBOURS {
            if !checkouts.contains(&checkout) {
                continue;
            }
            let expected: Vec<String> = NEIGHBOURS
                .iter()
                .filter(|(other, _, variable)| checkouts.contains(other) && *variable != own)
                .map(|(_, _, variable)| (*variable).to_owned())
                .collect();
            assert_eq!(
                neighbour_variables(&workspace.join(checkout).join("seen.txt")),
                expected,
                "{name}: {checkout}"
            );
            let missing: Vec<&str> = NEIGHBOURS
                .iter()
                .filter(|(other, _, _)| *other != checkout && !checkouts.contains(other))
                .map(|(other, _, _)| *other)
                .collect();
            let row = rows
                .iter()
                .find(|row| {
                    row["name"].as_str().is_some_and(|unit| {
                        unit.ends_with(NEIGHBOURS.iter().find(|n| n.0 == checkout).unwrap().1)
                    })
                })
                .unwrap_or_else(|| panic!("{name}: no row of {checkout}: {document}"));
            let notes = row["notes"].as_array().cloned().unwrap_or_default();
            assert_eq!(notes.len(), missing.len(), "{name}: {checkout}: {row}");
            for other in missing {
                assert!(
                    notes.iter().any(|note| {
                        note["level"] == "info"
                            && note["message"].as_str().is_some_and(|message| {
                                message.ends_with(&format!(
                                    "because the workspace has no checkout \"{other}\""
                                ))
                            })
                    }),
                    "{name}: {checkout}: {row}"
                );
            }
        }
        let (exit, document) = setup.json(&["down", "-w", name]);
        assert_eq!(exit, 0, "{name}: {document}");
    }
}

#[test]
fn up_refuses_an_optional_bind_to_a_unit_that_a_present_checkout_lacks() {
    let setup = Setup::new();
    setup.neighbours("apii");
    let workspace = setup.workspace_of("triage", &["shelf", "catalogue", "ledger"]);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    assert_eq!(document["fields"]["app"], "catalogue/apii", "{document}");
    for (checkout, _, _) in NEIGHBOURS {
        assert!(
            !workspace.join(checkout).join("seen.txt").exists(),
            "{checkout}"
        );
    }
}

#[test]
fn run_of_a_task_prints_one_line_per_skipped_bind_before_the_task_starts() {
    let setup = Setup::new();
    setup.neighbours("api");
    setup.workspace_of("triage", &["shelf"]);
    let (exit, stderr) = setup.text(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 0, "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    let checked = lines
        .iter()
        .position(|line| *line == "checked")
        .unwrap_or_else(|| panic!("the task printed nothing: {stderr}"));
    let skipped: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            line.starts_with("info: ")
                && line.contains(" unset, because the workspace has no checkout ")
        })
        .map(|(index, _)| index)
        .collect();
    assert_eq!(skipped.len(), 2, "{stderr}");
    assert!(skipped.iter().all(|index| *index < checked), "{stderr}");
    for (checkout, variable) in [("catalogue", "CATALOGUE_URL"), ("ledger", "LEDGER_URL")] {
        assert!(
            lines.iter().any(|line| line.contains(variable)
                && line.contains(&format!("no checkout \"{checkout}\""))),
            "{stderr}"
        );
    }
}

/// Returns the variable, unit and checkout of each entry of the `binds`
/// field of `document`.
fn listed_binds(document: &Value) -> Vec<(String, String, String, Value)> {
    document["fields"]["binds"]
        .as_array()
        .unwrap_or_else(|| panic!("no binds: {document}"))
        .iter()
        .map(|bind| {
            (
                bind["unit"].as_str().unwrap_or_default().to_owned(),
                bind["variable"].as_str().unwrap_or_default().to_owned(),
                bind["app"].as_str().unwrap_or_default().to_owned(),
                bind["checkout"].clone(),
            )
        })
        .collect()
}

#[test]
fn up_lists_every_required_bind_to_a_missing_checkout_in_one_failure() {
    let setup = Setup::new();
    let spec = provided(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/book" }"#,
    ) + &provided(
        "LIBRARY_PORT",
        r#"{ provided = "multiverse/port", app = "library/api", port = "http" }"#,
    );
    let workspace = setup.workspace(&spec);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    assert_eq!(document["fields"]["unit"], "shelf-web", "{document}");
    assert_eq!(document["fields"]["variable"], "LEDGER_URL", "{document}");
    assert_eq!(document["fields"]["app"], "ledger/book", "{document}");
    assert_eq!(document["fields"]["port"], "listen", "{document}");
    assert_eq!(
        listed_binds(&document),
        [
            (
                "shelf-web".to_owned(),
                "LEDGER_URL".to_owned(),
                "ledger/book".to_owned(),
                Value::from("ledger")
            ),
            (
                "shelf-web".to_owned(),
                "LIBRARY_PORT".to_owned(),
                "library/api".to_owned(),
                Value::from("library")
            ),
        ],
        "{document}"
    );
    let binds = &document["fields"]["binds"];
    assert_eq!(binds[1]["port"], "http", "{document}");
    assert!(
        binds[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("no checkout \"ledger\"")),
        "{document}"
    );
    assert!(!workspace.join("shelf/seen.txt").exists());
    let (exit, stderr) = setup.text(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{stderr}");
    let causes: Vec<&str> = stderr
        .lines()
        .filter(|line| line.trim_start().starts_with("cause:"))
        .collect();
    assert_eq!(causes.len(), 2, "{stderr}");
    for (cause, variable) in causes.iter().zip(["LEDGER_URL", "LIBRARY_PORT"]) {
        assert!(cause.contains(variable), "{stderr}");
    }
}

#[test]
fn up_lists_the_wrong_binds_of_two_processes_in_two_checkouts_in_one_failure() {
    let setup = Setup::new();
    let ledger = |name: &str| {
        provided(
            name,
            r#"{ provided = "multiverse/url", app = "ledger/book" }"#,
        )
    };
    setup.repository(
        "catalogue",
        &[
            ("mxv.toml", &neighbour("api")),
            ("starmap.toml", &ledger("LEDGER_URL")),
        ],
    );
    setup.repository(
        "shelf",
        &[
            ("mxv.toml", &neighbour("web")),
            ("starmap.toml", &ledger("BOOKS_URL")),
        ],
    );
    let workspace = setup.workspace_of("triage", &["catalogue", "shelf"]);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    assert_eq!(
        listed_binds(&document),
        [
            (
                "catalogue-api".to_owned(),
                "LEDGER_URL".to_owned(),
                "ledger/book".to_owned(),
                Value::from("ledger")
            ),
            (
                "shelf-web".to_owned(),
                "BOOKS_URL".to_owned(),
                "ledger/book".to_owned(),
                Value::from("ledger")
            ),
        ],
        "{document}"
    );
    assert_eq!(document["fields"]["unit"], "catalogue-api", "{document}");
    for checkout in ["catalogue", "shelf"] {
        assert!(
            !workspace.join(checkout).join("seen.txt").exists(),
            "{checkout}"
        );
    }
}

/// Returns the needs table of the harness, which needs the `http` port of
/// each repository of `repos`, a need name and an origin each.
fn needs_of(repos: &[(&str, &str)]) -> String {
    repos
        .iter()
        .map(|(need, repo)| format!("\n[needs.{need}]\nrepo = \"{repo}\"\nfrom = \"http\"\n"))
        .collect()
}

impl Setup {
    /// Makes the repository `harness`, whose process `web` writes its
    /// environment to `seen.txt`, whose `mxv.toml` declares `needs` and
    /// whose starmap file is `spec`.
    fn harness(&self, needs: &str, spec: &str) {
        self.repository(
            "harness",
            &[
                ("mxv.toml", &(neighbour("web") + needs)),
                ("starmap.toml", spec),
            ],
        );
    }

    /// Returns the host port that the workspace `name` holds for `port`.
    fn port_of(&self, name: &str, port: &str) -> u64 {
        let (exit, shown) = self.json(&["show", name]);
        assert_eq!(exit, 0, "{shown}");
        shown["data"][0]["ports"][port]
            .as_u64()
            .unwrap_or_else(|| panic!("no port {port}: {shown}"))
    }
}

#[test]
fn a_need_whose_repo_holds_a_query_or_a_fragment_is_refused_and_no_output_quotes_either() {
    let repo = "https://h.example/acme/auth.git?access_token=SENTINEL41#frag-SENTINEL42";
    for (name, spec) in [
        (
            "required",
            provided(
                "AUTH_URL",
                r#"{ provided = "multiverse/url", need = "auth-http" }"#,
            ),
        ),
        (
            "optional",
            optional(
                "AUTH_URL",
                r#"{ provided = "multiverse/url", need = "auth-http" }"#,
            ),
        ),
    ] {
        let setup = Setup::new();
        setup.harness(&needs_of(&[("auth-http", repo)]), &spec);
        setup.workspace_of("drive", &["harness"]);
        let (_, document) = setup.json(&["up", "-w", "drive"]);
        let (_, text) = setup.text(&["up", "-w", "drive"]);
        let (_, status) = setup.json(&["status", "-w", "drive"]);
        let (_, added) = setup.json(&["add", "-w", "drive", "--repo", "harness", "--dry-run"]);
        for output in [
            document.to_string(),
            text,
            status.to_string(),
            added.to_string(),
        ] {
            for leaked in [
                "SENTINEL41",
                "SENTINEL42",
                "access_token",
                "frag-",
                "h.example",
            ] {
                assert!(!output.contains(leaked), "{name}: {leaked} in {output}");
            }
        }
    }
}

#[test]
fn up_gives_a_need_bind_the_url_of_its_repositorys_port_whatever_the_checkouts_folder() {
    let setup = Setup::new();
    let origin = format!("file://{}", setup.root().join("dispatcher.git").display());
    setup.harness(
        &needs_of(&[("dispatcher-http", &origin)]),
        &provided(
            "DISPATCHER_URL",
            r#"{ provided = "multiverse/url", need = "dispatcher-http" }"#,
        ),
    );
    setup.repository("dispatcher", &[("mxv.toml", &neighbour("api"))]);
    for (name, folder, args) in [
        ("drive", "dispatcher", vec![]),
        ("renamed", "disp", vec!["--as", "disp"]),
    ] {
        let mut new = vec!["new", name, "--repo", "harness", "--repo", "dispatcher"];
        new.extend(args);
        let (exit, document) = setup.json(&new);
        assert_eq!(exit, 0, "{document}");
        setup.others.borrow_mut().push(name.to_owned());
        let (exit, document) = setup.json(&["up", "-w", name]);
        assert_eq!(exit, 0, "{document}");
        let port = setup.port_of(name, &format!("{folder}-http"));
        let vars = seen(
            &setup
                .root()
                .join("workspaces")
                .join(name)
                .join("harness/seen.txt"),
        );
        assert!(
            vars.contains(&(
                "DISPATCHER_URL".to_owned(),
                format!("http://127.0.0.1:{port}")
            )),
            "{name}: {vars:?}"
        );
    }
}

#[test]
fn up_refuses_need_binds_to_missing_repositories_and_adds_them_with_mxv_add() {
    let setup = Setup::new();
    setup.harness(
        &needs_of(&[
            ("dispatcher-http", "github.com/acme/dispatcher"),
            ("agent-http", "github.com/acme/agent"),
        ]),
        &(provided(
            "DISPATCHER_URL",
            r#"{ provided = "multiverse/url", need = "dispatcher-http" }"#,
        ) + &provided(
            "AGENT_PORT",
            r#"{ provided = "multiverse/port", need = "agent-http" }"#,
        )),
    );
    let workspace = setup.workspace_of("drive", &["harness"]);
    let (exit, document) = setup.json(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    let binds = document["fields"]["binds"].as_array().unwrap();
    let found: Vec<(&str, &str, &str)> = binds
        .iter()
        .map(|bind| {
            (
                bind["variable"].as_str().unwrap(),
                bind["need"].as_str().unwrap(),
                bind["repo"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("AGENT_PORT", "agent-http", "github.com/acme/agent"),
            (
                "DISPATCHER_URL",
                "dispatcher-http",
                "github.com/acme/dispatcher"
            ),
        ],
        "{document}"
    );
    for bind in binds {
        assert!(
            bind["file"]
                .as_str()
                .is_some_and(|file| file.ends_with("harness/mxv.toml")),
            "{document}"
        );
    }
    assert!(!workspace.join("harness/seen.txt").exists());
    let (exit, stderr) = setup.text(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{stderr}");
    let help = stderr
        .lines()
        .find(|line| line.trim_start().starts_with("help:"))
        .unwrap_or_else(|| panic!("no help line: {stderr}"));
    assert!(
        help.contains("`mxv add --workspace drive --needed`"),
        "{stderr}"
    );
}

#[test]
fn a_need_bind_beside_app_and_port_reports_an_empty_app_the_listen_port_and_no_checkout() {
    let setup = Setup::new();
    setup.harness(
        &needs_of(&[("dispatcher-http", "github.com/acme/dispatcher")]),
        &provided(
            "DISPATCHER_URL",
            r#"{ provided = "multiverse/url", need = "dispatcher-http", app = "dispatcher/api", port = "http" }"#,
        ),
    );
    setup.workspace_of("drive", &["harness"]);
    let (exit, document) = setup.json(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
    let bind = &document["fields"]["binds"][0];
    assert_eq!(bind["need"], "dispatcher-http", "{document}");
    assert_eq!(bind["app"], "", "{document}");
    assert_eq!(bind["port"], "listen", "{document}");
    assert_eq!(bind["checkout"], Value::Null, "{document}");
    // The failure's own fields repeat the first bind's unit and port.
    assert_eq!(document["fields"]["app"], "", "{document}");
    assert_eq!(document["fields"]["port"], "listen", "{document}");
}

#[test]
fn a_folder_bind_to_a_missing_checkout_names_the_likely_repository_and_keeps_the_hint() {
    let setup = Setup::new();
    setup.harness(
        &needs_of(&[("dispatcher-http", "github.com/acme/dispatcher")]),
        &provided(
            "DISPATCHER_URL",
            r#"{ provided = "multiverse/url", app = "dispatcher/api" }"#,
        ),
    );
    setup.workspace_of("drive", &["harness"]);
    let (exit, document) = setup.json(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{document}");
    let bind = &document["fields"]["binds"][0];
    assert!(
        bind["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(
                "names the repository \"github.com/acme/dispatcher\", which is likely the one to add"
            )),
        "{document}"
    );
    assert_eq!(bind["repo"], Value::Null, "{document}");
    assert!(
        !document["recovery"].to_string().contains("mxv add"),
        "{document}"
    );
    assert!(
        document["recovery"]
            .to_string()
            .contains("change the bind of DISPATCHER_URL"),
        "{document}"
    );
}

#[test]
fn a_needs_repository_url_with_a_password_is_refused_and_never_reaches_the_failure_or_its_recovery()
{
    let setup = Setup::new();
    setup.harness(
        &needs_of(&[(
            "ledger-http",
            "https://someone:s3cret@github.com/acme/ledger",
        )]),
        &provided(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
        ),
    );
    setup.workspace_of("drive", &["harness"]);
    let (exit, document) = setup.json(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{document}");
    assert!(!document.to_string().contains("s3cret"), "{document}");
    assert!(!document.to_string().contains("someone"), "{document}");
    let (exit, stderr) = setup.text(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{stderr}");
    assert!(!stderr.contains("s3cret"), "{stderr}");
    assert!(!stderr.contains("left the password out"), "{stderr}");
}

#[test]
fn a_needs_repository_url_keeps_its_user_name_and_is_added_by_its_short_form_or_its_need() {
    let setup = Setup::new();
    setup.harness(
        &needs_of(&[("ledger-http", "ssh://git@github.com/acme/ledger")]),
        &provided(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
        ),
    );
    setup.workspace_of("drive", &["harness"]);
    let (exit, document) = setup.json(&["up", "-w", "drive"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["fields"]["binds"][0]["repo"], "ssh://git@github.com/acme/ledger",
        "{document}"
    );
    let run = |call: &str| serde_json::json!({"kind": "run", "call": call});
    assert_eq!(
        document["recovery"],
        run("mxv add --workspace drive --repo github.com/acme/ledger"),
        "{document}"
    );
    assert_eq!(
        document["alternatives"],
        serde_json::json!([run("mxv add --workspace drive --needed")]),
        "{document}"
    );
}

/// The workspace manifest of the example company's case C: the shared
/// staging auth service is deployed, so the workspace needs no checkout
/// `auth`, and the shelf's own entry gives it a URL of its own.
const DEPLOYED_AUTH: &str = r#"[deployed.auth]
repo = "github.com/acme/auth"
url = "https://auth.staging.acme.example"

[deployed.auth.consumers."shelf/web"]
AUTH_ADMIN_URL = { url = "https://auth.staging.acme.example/admin" }
"#;

#[test]
fn up_starts_a_process_whose_required_bind_names_a_deployed_provider_without_its_checkout() {
    let setup = Setup::new();
    let spec = provided(
        "AUTH_API_URL",
        r#"{ provided = "multiverse/url", app = "auth/api" }"#,
    ) + &provided(
        "AUTH_ADMIN_URL",
        r#"{ provided = "multiverse/url", app = "auth/api" }"#,
    );
    let workspace = setup.workspace(&spec);
    write_text(&workspace.join("mxv.toml"), DEPLOYED_AUTH);
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let vars = seen(&workspace.join("shelf/seen.txt"));
    let value = |name: &str| {
        vars.iter()
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| panic!("no {name}: {vars:?}"))
    };
    assert_eq!(value("AUTH_API_URL"), "https://auth.staging.acme.example");
    assert_eq!(
        value("AUTH_ADMIN_URL"),
        "https://auth.staging.acme.example/admin"
    );
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    let deployed = &status["summary"]["deployed"];
    assert_eq!(deployed[0]["folder"], "auth", "{status}");
    assert_eq!(deployed[0]["repo"], "github.com/acme/auth", "{status}");
    assert_eq!(
        deployed[0]["url"], "https://auth.staging.acme.example",
        "{status}"
    );
    assert_eq!(deployed[0]["consumers"][0]["consumer"], "shelf/web");
    assert_eq!(deployed[0]["consumers"][0]["variable"], "AUTH_ADMIN_URL");
    let (exit, text) = setup.text(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{text}");
}

#[test]
fn up_refuses_a_deployed_table_beside_a_checkout_of_the_same_folder() {
    let setup = Setup::new();
    let workspace = setup.workspace(&provided(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
    ));
    write_text(
        &workspace.join("mxv.toml"),
        "[deployed.catalogue]\nurl = \"https://catalogue.staging.acme.example\"\n",
    );
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(document["code"], "mxv::manifest::invalid", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("checkout `catalogue`"), "{document}");
    assert!(!workspace.join("shelf/seen.txt").exists());
}

#[test]
fn a_checkouts_own_deployed_table_marks_nothing_deployed_and_status_warns() {
    let setup = Setup::new();
    setup.repository("catalogue", &[("mxv.toml", CATALOGUE)]);
    setup.repository(
        "shelf",
        &[
            (
                "mxv.toml",
                &format!("{SHELF}\n[deployed.auth]\nurl = \"https://auth.staging.acme.example\"\n"),
            ),
            (
                "starmap.toml",
                &provided(
                    "AUTH_API_URL",
                    r#"{ provided = "multiverse/url", app = "auth/api" }"#,
                ),
            ),
        ],
    );
    let (exit, document) = setup.json(&["new", "triage", "--repo", "catalogue", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(status["summary"]["deployed"], serde_json::json!([]));
    assert!(
        status["summary"]["warnings"]
            .to_string()
            .contains("only the workspace manifest marks a provider as deployed"),
        "{status}"
    );
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_ne!(exit, 0, "{document}");
    assert_eq!(
        document["code"], "mxv::manifest::provided_unknown",
        "{document}"
    );
}

#[test]
fn a_linked_workspace_manifests_deployed_tables_are_dropped_with_a_warning() {
    // The workspace has two checkouts, so the merged manifest reads the
    // workspace manifest as one of several files.
    let links: [(&str, Link); 2] = [
        ("symbolic link", |from, to| {
            std::os::unix::fs::symlink(from, to)
        }),
        ("hard link", |from, to| std::fs::hard_link(from, to)),
    ];
    for (kind, link) in links {
        let setup = Setup::new();
        let workspace = setup.workspace(&provided(
            "AUTH_API_URL",
            r#"{ provided = "multiverse/url", app = "auth/api" }"#,
        ));
        let elsewhere = setup.root().join("elsewhere.toml");
        write_text(&elsewhere, DEPLOYED_AUTH);
        link(&elsewhere, &workspace.join("mxv.toml")).unwrap();
        let (exit, status) = setup.json(&["status", "-w", "triage"]);
        assert_eq!(exit, 0, "{kind}: {status}");
        assert_eq!(
            status["summary"]["deployed"],
            serde_json::json!([]),
            "{kind}"
        );
        let warnings = status["summary"]["warnings"].to_string();
        assert!(
            warnings.contains("symbolic link or a hard link")
                && warnings.contains("replace the link with a regular file"),
            "{kind}: {status}"
        );
        let (exit, document) = setup.json(&["up", "-w", "triage"]);
        assert_ne!(exit, 0, "{kind}: {document}");
        assert_eq!(
            document["code"], "mxv::manifest::provided_unknown",
            "{kind}: {document}"
        );
        assert!(!workspace.join("shelf/seen.txt").exists(), "{kind}");
    }
}

/// Makes the file at its second path a link of the file at its first.
type Link = fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>;

/// The catalogue's manifest where `api` adds `api` to the workspace's
/// `order` file before it is ready.
const ORDERED_CATALOGUE: &str = "ports = [\"http\"]\n\n[processes.api]\nargv = [\"sh\", \"-c\", \"echo api >> ../order; echo ready; exec sleep 60\"]\nports = { PORT = \"http\" }\nlisten = \"http\"\nready = { log = \"^ready$\" }\n";

/// The shelf's manifest where the oneshot `seed` runs after the
/// catalogue's `api` and `web` runs after `seed`, and each adds its name to
/// the workspace's `order` file.
const SEEDED_SHELF: &str = "[processes.seed]\nargv = [\"sh\", \"-c\", \"echo seed >> ../order\"]\noneshot = true\ndepends_on = [\"catalogue/api\"]\n\n[processes.web]\nargv = [\"sh\", \"-c\", \"echo web >> ../order; echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\ndepends_on = [\"seed\"]\n";

#[test]
fn a_oneshot_seed_runs_after_another_checkouts_unit_and_before_its_dependent_and_a_second_up_leaves_it_alone()
 {
    let setup = Setup::new();
    let workspace = setup.workspace("");
    write_text(&workspace.join("catalogue/mxv.toml"), ORDERED_CATALOGUE);
    write_text(&workspace.join("shelf/mxv.toml"), SEEDED_SHELF);

    let (exit, first) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    assert_eq!(
        fs::read_to_string(workspace.join("order")).unwrap(),
        "api\nseed\nweb\n"
    );

    let (exit, second) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{second}");
    assert_eq!(
        fs::read_to_string(workspace.join("order")).unwrap(),
        "api\nseed\nweb\n"
    );
}

#[test]
fn a_failing_oneshot_fails_up_and_its_dependent_does_not_start() {
    let setup = Setup::new();
    let workspace = setup.workspace("");
    write_text(&workspace.join("catalogue/mxv.toml"), ORDERED_CATALOGUE);
    write_text(
        &workspace.join("shelf/mxv.toml"),
        &SEEDED_SHELF.replace("echo seed >> ../order", "echo seed >> ../order; exit 3"),
    );

    let (exit, failure) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{failure}");
    assert_eq!(
        fs::read_to_string(workspace.join("order")).unwrap(),
        "api\nseed\n",
        "{failure}"
    );
}

#[test]
fn up_refuses_a_unit_that_depends_on_a_checkout_the_workspace_lacks_and_names_mxv_add() {
    let setup = Setup::new();
    let workspace = setup.workspace("");
    write_text(
        &workspace.join("shelf/mxv.toml"),
        "[processes.web]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\ndepends_on = [\"ledger/api\"]\n",
    );

    let (exit, failure) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{failure}");
    assert_eq!(failure["code"], "mxv::manifest::no_checkout", "{failure}");
    assert_eq!(failure["fields"]["checkout"], "ledger", "{failure}");
    assert_eq!(failure["fields"]["line"], 4, "{failure}");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .ends_with("mxv.toml\":4: `web` depends on `ledger/api`, and the workspace has no checkout `ledger` and marks it deployed in no `[deployed.*]` table"),
        "{failure}"
    );
    assert_eq!(failure["recovery"]["kind"], "run", "{failure}");
    assert!(
        failure["recovery"]
            .to_string()
            .contains("mxv add --workspace triage --repo <PATH|ORIGIN> --as ledger"),
        "{failure}"
    );
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert!(
        !status.to_string().contains("\"running\""),
        "no unit starts: {status}"
    );
}
