//! End-to-end tests of the secret variables of a process's starmap file.
//! Each test builds the repository `dispatch`, with a bare origin of its
//! own, in a temporary directory, and runs the built `mxv` binary with its
//! own state directory and workspace root there.
//!
//! The tests read no real store. A fake `op` program, first on `PATH`,
//! answers each 1Password read with a fake value or fails, and logs each
//! run, so a test can tell that mxv never ran it. Every run sets
//! `MXV_TEST_KEYCHAIN`, so the debug build of mxv keeps the saved secrets
//! in `state/mxv/test-keychain` under the test's temporary directory and
//! never reads or deletes an item of the login Keychain. One test declares
//! a secret without a bind, which mxv reads from that directory, and saves
//! a fake value there to show that mxv reads it from there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests make their repository with its files in one commit, and the helper also makes an empty one"
)]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use multiverse::{Approvals, Runs, Store};
use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};
use crate::test_ports::PortBlock;

/// The reference of the dispatcher's client secret.
const REFERENCE: &str = "op://acme-staging/auth-client-dispatcher/credential";

/// The fake value that the fake `op` gives for [`REFERENCE`].
const FAKE_VALUE: &str = "fake-client-secret-0042";

/// The manifest: `dispatcher` reads `dispatcher/starmap.toml`, which no
/// other unit reads, and writes its
/// environment to `seen.txt`, `web` depends on it, and `notes` depends on
/// nothing. Each writes a file once it starts and is ready once it prints
/// `ready`. The `[secrets.client_secret]` table checks the client secret's
/// reference and names how to sign in.
const MANIFEST: &str = r#"[processes.dispatcher]
argv = ["sh", "-c", "env > seen.txt; echo ready; exec sleep 60"]
ready = { log = "^ready$" }
starmap = "dispatcher/starmap.toml"

[processes.web]
argv = ["sh", "-c", "touch web-started; echo ready; exec sleep 60"]
ready = { log = "^ready$" }
depends_on = ["dispatcher"]

[processes.notes]
argv = ["sh", "-c", "touch notes-started; echo ready; exec sleep 60"]
ready = { log = "^ready$" }

[secrets.client_secret]
check = ["op", "read", "op://acme-staging/auth-client-dispatcher/credential"]
sign_in = "op signin --account acme.1password.com"
"#;

/// The dispatcher's starmap file: a required client secret from
/// 1Password.
const SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/auth-client-dispatcher/credential" }
"#;

/// A temporary directory with the repository `dispatch`, a fake `op`, a
/// workspace root, a state directory and a block of host ports.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The host ports that `mxv up` allocates from.
    ports: PortBlock,
}

impl Setup {
    /// Returns the setup, whose fake `op` gives [`FAKE_VALUE`] when `works`
    /// and otherwise fails as an `op` that is not signed in does.
    fn new(works: bool) -> Self {
        Self::with_spec(works, SPEC)
    }

    /// Returns the setup of [`Setup::new`] whose dispatcher's starmap file
    /// is `spec`.
    fn with_spec(works: bool, spec: &str) -> Self {
        Self::with_files(works, MANIFEST, spec)
    }

    /// Returns the setup of [`Setup::new`] whose repository holds the
    /// manifest `manifest` and the dispatcher's starmap file `spec`.
    fn with_files(works: bool, manifest: &str, spec: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let setup = Self {
            dir,
            ports: PortBlock::claim(),
        };
        let root = setup.root();
        let config = root.join("config/mxv/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        write_text(&config, &setup.ports.config_line());
        setup.fake_op(works);
        setup.repository(manifest, spec);
        let (exit, document) = setup.json(&["new", "triage", "--repo", "dispatch"]);
        assert_eq!(exit, 0, "{document}");
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// The directory of the fake `op`, which comes first on `PATH`.
    fn bin(&self) -> PathBuf {
        self.root().join("bin")
    }

    /// The file that the fake `op` appends its arguments to each time it
    /// runs.
    fn op_log(&self) -> PathBuf {
        self.root().join("op.log")
    }

    /// Writes the fake `op`. Each run appends its first argument to
    /// [`Setup::op_log`]. `op inject` replaces the client secret's
    /// placeholder in its standard input with [`FAKE_VALUE`], and `op
    /// read` prints it; a failing `op` prints that it is not signed in and
    /// exits 1.
    fn fake_op(&self, works: bool) {
        let body = if works {
            format!(
                "case \"$1\" in\n  inject) sed -e 's#{{{{ {REFERENCE} }}}}#{FAKE_VALUE}#g' ;;\n  read) printf '%s' '{FAKE_VALUE}' ;;\n  *) exit 2 ;;\nesac\n"
            )
        } else {
            "echo '[ERROR] you are not currently signed in' >&2\nexit 1\n".to_owned()
        };
        self.fake_op_script(&body);
    }

    /// Writes a fake `op` that appends its first argument to
    /// [`Setup::op_log`] and then runs the shell text `body`.
    fn fake_op_script(&self, body: &str) {
        let log = self.op_log();
        let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\n{body}", log.display());
        let op = self.bin().join("op");
        fs::create_dir_all(op.parent().unwrap()).unwrap();
        write_text(&op, &script);
        fs::set_permissions(&op, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Makes the clone `dispatch` of a bare origin `dispatch.git`, whose
    /// one commit on `main` holds the manifest and the dispatcher's starmap
    /// file `spec`.
    fn repository(&self, manifest: &str, spec: &str) {
        let root = self.root();
        let seed = root.join("dispatch-seed");
        fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "--quiet", "--initial-branch=main"]);
        for (path, text) in [("mxv.toml", manifest), ("dispatcher/starmap.toml", spec)] {
            fs::create_dir_all(seed.join(path).parent().unwrap()).unwrap();
            write_text(&seed.join(path), text);
            git(&seed, &["add", path]);
        }
        git(&seed, &["commit", "--quiet", "-m", "Start"]);
        git(
            &root,
            &[
                "clone",
                "--quiet",
                "--bare",
                "dispatch-seed",
                "dispatch.git",
            ],
        );
        fs::remove_dir_all(&seed).unwrap();
        git(&root, &["clone", "--quiet", "dispatch.git", "dispatch"]);
        git(
            &root.join("dispatch"),
            &["remote", "set-url", "origin", "../dispatch.git"],
        );
    }

    /// The workspace's checkout.
    fn checkout(&self) -> PathBuf {
        self.root().join("workspaces/triage/dispatch")
    }

    /// Returns the command `mxv` with `args`, a home directory, base
    /// directories, a workspace root of its own, and the fake `op` first
    /// on `PATH`.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        assert_only_the_fake_op_is_on_path(&self.bin());
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", format!("{}:{PATH}", self.bin().display()))
            .envs(GIT_ENV.iter().copied())
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        self.json_with(args, &[])
    }

    /// Runs `mxv` with `args`, `--json` and the variables `vars` added to
    /// its environment, and returns the exit code and the JSON document.
    fn json_with(&self, args: &[&str], vars: &[(&str, &str)]) -> (i32, Value) {
        let output = self
            .command(args)
            .envs(vars.iter().copied())
            .arg("--json")
            .output()
            .unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Grants every secret reference that the workspace's units read, as a
    /// person at a terminal would by answering yes to `mxv up`, when they
    /// read one.
    fn grant_secrets(&self) {
        self.grant_references(1);
    }

    /// Grants the `count` secret references that the workspace's units
    /// read, as a person at a terminal would by answering yes to `mxv up`.
    fn grant_references(&self, count: usize) {
        let state = self.root().join("state/mxv");
        let store = Store::new(state.join("workspaces"));
        let runs = Runs::new(&state);
        let name = multiverse::WorkspaceName::try_from("triage".to_owned()).unwrap();
        let workspace = store.read(&name).unwrap().unwrap();
        let id = match &workspace.id {
            Some(id) => id.clone(),
            None => {
                let lock = runs.lock(&name).unwrap();
                runs.stable_id(&lock, &store, &name).unwrap()
            }
        };
        let workspace = store.read(&name).unwrap().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap();
        let ask = runs
            .secret_granting(&id, &workspace, &manifest, &[])
            .unwrap()
            .asks
            .pop()
            .expect("the dispatcher reads a reference that no person granted");
        assert_eq!(ask.secrets().len(), count, "{:?}", ask.secrets());
        runs.grant_secrets(&ask).unwrap();
        assert!(
            runs.secret_granting(&id, &workspace, &manifest, &[])
                .unwrap()
                .asks
                .is_empty(),
            "the grant covers the reference"
        );
    }

    /// Approves the check and `sign_in` of every `[secrets.*]` table of the
    /// workspace, as a person at a terminal would by answering yes to `mxv
    /// preflight`.
    fn approve_checks(&self) {
        let state = self.root().join("state/mxv");
        let store = Store::new(state.join("workspaces"));
        let name = multiverse::WorkspaceName::try_from("triage".to_owned()).unwrap();
        let workspace = store.read(&name).unwrap().unwrap();
        let secrets = workspace.secrets().unwrap();
        let secrets: Vec<(&str, &multiverse::Secret)> = secrets
            .iter()
            .map(|(name, secret, _)| (name.as_str(), secret))
            .collect();
        Approvals::in_state(&state, &workspace.approval_scope())
            .approve(&secrets)
            .unwrap();
    }

    /// Writes `line` as the only line of the approvals file, with the
    /// workspace's scope, the name of the first `[secrets.*]` table and its
    /// check as the fields that `line` gives them, as an earlier approval
    /// would have.
    fn plant_approval(&self, line: impl FnOnce(&str, &str, &[String]) -> Value) {
        let state = self.root().join("state/mxv");
        let store = Store::new(state.join("workspaces"));
        let name = multiverse::WorkspaceName::try_from("triage".to_owned()).unwrap();
        let workspace = store.read(&name).unwrap().unwrap();
        let secrets = workspace.secrets().unwrap();
        let (name, secret, _) = &secrets[0];
        let text = format!(
            "{}\n",
            line(&workspace.approval_scope(), name, secret.check.words())
        );
        fs::create_dir_all(&state).unwrap();
        write_text(&state.join("preflight-approved"), &text);
    }

    /// Returns each file under the state and data directories whose text
    /// holds [`FAKE_VALUE`].
    fn files_holding_the_value(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for dir in ["state", "data"] {
            holding(&self.root().join(dir), &mut found);
        }
        found
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.json(&["down", "-w", "triage"]);
    }
}

/// Adds each file under `dir` whose bytes hold [`FAKE_VALUE`] to `found`.
fn holding(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            holding(&path, found);
        } else if kind.is_file()
            && fs::read(&path).is_ok_and(|bytes| {
                bytes
                    .windows(FAKE_VALUE.len())
                    .any(|window| window == FAKE_VALUE.as_bytes())
            })
        {
            found.push(path);
        }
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

/// Returns the row of `document` for the unit `name`.
fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name} in {document}"))
}

/// Returns the one failure of `document`.
fn failure(document: &Value) -> &Value {
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    &failures[0]
}

/// Panics unless the fake `op` in `bin` is an executable file and no
/// directory of [`PATH`] holds an `op`, so `mxv` can never run the real
/// 1Password CLI in a test.
fn assert_only_the_fake_op_is_on_path(bin: &Path) {
    let fake = bin.join("op");
    let mode = fs::metadata(&fake).map(|metadata| metadata.permissions().mode());
    assert!(
        mode.is_ok_and(|mode| mode & 0o111 != 0),
        "the fake op at {} is missing or not executable, so a test could run the real op",
        fake.display()
    );
    for dir in PATH.split(':') {
        let real = Path::new(dir).join("op");
        assert!(
            !real.exists(),
            "{} lies on the test PATH, so a test could run the real op",
            real.display()
        );
    }
}

#[test]
fn the_test_path_holds_no_op_but_the_fake() {
    let setup = Setup::new(true);
    assert_only_the_fake_op_is_on_path(&setup.bin());
}

#[test]
fn a_granted_secret_reaches_the_process_and_no_file_of_mxv_or_phase_holds_its_value() {
    let setup = Setup::new(true);
    setup.grant_secrets();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["failures"], Value::Array(Vec::new()), "{document}");
    let seen = fs::read_to_string(setup.checkout().join("seen.txt")).unwrap();
    assert!(
        seen.lines()
            .any(|line| line == format!("CLIENT_SECRET={FAKE_VALUE}")),
        "the dispatcher did not receive the secret"
    );
    assert_eq!(setup.files_holding_the_value(), Vec::<PathBuf>::new());
    assert!(!document.to_string().contains(FAKE_VALUE));
}

#[test]
fn a_failed_start_hides_the_secret_that_the_unit_wrote_to_its_log() {
    let manifest = MANIFEST.replace(
        "env > seen.txt; echo ready; exec sleep 60",
        "echo refused $CLIENT_SECRET; echo see https://me:$CLIENT_SECRET@auth.example.com/x; exit 1",
    );
    assert_ne!(manifest, MANIFEST);
    let setup = Setup::with_files(true, &manifest, SPEC);
    setup.grant_secrets();

    let output = setup.command(&["up", "-w", "triage"]).output().unwrap();

    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(
        errors.contains(
            "\nmxv: the last lines that dispatcher wrote to its log:\n  dispatcher | refused <secret>\n  dispatcher | see https://auth.example.com/x\n"
        ),
        "{errors}"
    );
    assert!(!errors.contains(FAKE_VALUE), "{errors}");
}

#[test]
fn a_failed_start_names_the_units_that_a_missing_secret_kept_from_starting_too() {
    let manifest = MANIFEST.replace("touch notes-started; echo ready; exec sleep 60", "exit 1");
    assert_ne!(manifest, MANIFEST);
    let setup = Setup::with_files(true, &manifest, SPEC);

    let output = setup
        .command(&["up", "-w", "triage", "--no-input"])
        .output()
        .unwrap();

    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(
        errors.contains("the unit notes exited with code 1"),
        "{errors}"
    );
    assert!(
        errors.ends_with(
            "\nmxv: dispatcher and web did not start, and nothing of the workspace triage runs.\n"
        ),
        "{errors}"
    );
}

#[test]
fn an_ungranted_secret_fails_only_its_unit_and_its_dependents_say_why_without_running_op() {
    let setup = Setup::new(true);

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    assert_eq!(failure["key"], "dispatcher", "{document}");
    assert_eq!(failure["fields"]["unit"], "dispatcher", "{document}");
    assert_eq!(failure["fields"]["variable"], "CLIENT_SECRET", "{document}");
    assert_eq!(failure["fields"]["store"], "1password", "{document}");
    assert_eq!(failure["fields"]["reference"], REFERENCE, "{document}");
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
    let web = row(&document, "web");
    assert_ne!(web["state"], "running", "{document}");
    assert!(
        web["notes"].to_string().contains("depends on dispatcher"),
        "{document}"
    );
    assert!(setup.checkout().join("notes-started").exists());
    assert!(!setup.checkout().join("web-started").exists());
    assert!(!setup.checkout().join("seen.txt").exists());
    assert!(
        !setup.op_log().exists(),
        "mxv ran op for an ungranted reference"
    );
}

#[test]
fn the_refusal_of_an_ungranted_secret_escapes_its_reference() {
    let spec = SPEC.replace("acme-staging", "li\\u2028ne co\\u200Bpy re\\u202Everse");
    assert_ne!(spec, SPEC);
    let setup = Setup::with_spec(true, &spec);

    for verb in ["up", "restart"] {
        let (exit, document) = setup.json(&[verb, "-w", "triage", "--no-input"]);

        assert_eq!(exit, 1, "{document}");
        let failure = failure(&document);
        assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
        let reference = failure["fields"]["reference"].as_str().unwrap();
        assert!(reference.contains("li\u{2028}ne"), "{document}");
        let message = failure["message"].as_str().unwrap();
        assert!(
            message.contains("li\\u{2028}ne co\\u{200b}py re\\u{202e}verse"),
            "{message:?}"
        );
        assert!(
            !message.contains(['\u{2028}', '\u{200b}', '\u{202e}']),
            "{message:?}"
        );
    }
}

#[test]
fn a_store_that_cannot_read_a_granted_secret_names_the_table_of_a_sign_in_that_no_one_approved() {
    let setup = Setup::new(false);
    setup.grant_secrets();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(failure["fields"]["unit"], "dispatcher", "{document}");
    assert_eq!(
        failure["fields"]["sign_in_table"], "client_secret",
        "{document}"
    );
    assert!(failure["fields"].get("sign_in").is_none(), "{document}");
    assert!(
        !document.to_string().contains("op signin"),
        "mxv quoted the sign_in command: {document}"
    );
    let recovery = failure["recovery"].to_string();
    assert!(recovery.contains("`[secrets.client_secret]`"), "{document}");
    assert!(
        recovery.contains("the way you normally do, or ask the repository's owner how"),
        "{document}"
    );
    assert!(!recovery.contains("sign_in"), "{document}");
    assert_eq!(
        failure["recovery"]["then"]["kind"], "terminal",
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
    assert!(setup.op_log().exists(), "mxv did not run op");
}

#[test]
fn an_op_that_is_not_on_path_is_installed_by_a_person_before_anyone_signs_in() {
    let setup = Setup::new(false);
    setup.grant_secrets();
    setup.approve_checks();
    let output = setup
        .command(&["up", "-w", "triage", "--json"])
        .env("PATH", PATH)
        .output()
        .unwrap();

    let document: Value = serde_json::from_slice(&output.stdout).unwrap();

    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    let message = failure["message"].as_str().unwrap();
    assert!(message.contains("mxv found no 1Password CLI, `op`, on PATH"));
    let recovery = &failure["recovery"];
    assert!(
        recovery["repair"]
            .as_str()
            .unwrap()
            .starts_with("let a person do this: install the 1Password CLI, `op`,"),
        "{document}"
    );
    assert_eq!(recovery["then"]["kind"], "terminal", "{document}");
}

#[test]
fn a_store_that_cannot_read_a_granted_secret_quotes_the_approved_sign_in_of_its_table() {
    let setup = Setup::new(false);
    setup.grant_secrets();
    setup.approve_checks();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(
        failure["fields"]["sign_in_table"], "client_secret",
        "{document}"
    );
    assert_eq!(
        failure["fields"]["sign_in"], "op signin --account acme.1password.com",
        "{document}"
    );
    let recovery = &failure["recovery"];
    assert!(
        recovery["repair"].as_str().unwrap().starts_with("sign in with `op signin --account acme.1password.com`, the sign_in of `[secrets.client_secret]` that a person approved"),
        "{document}"
    );
    // An agent may run what the person approved.
    assert_eq!(recovery["then"]["kind"], "run", "{document}");
    assert_eq!(
        recovery["then"]["call"], "mxv up --workspace triage dispatcher",
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
}

/// Asserts that `up` fails the dispatcher for want of its secret, names
/// the table and quotes no `sign_in`, neither the manifest's nor `stale`.
fn assert_up_withholds_the_sign_in(setup: &Setup, stale: &str) {
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(
        failure["fields"]["sign_in_table"], "client_secret",
        "{document}"
    );
    assert!(failure["fields"].get("sign_in").is_none(), "{document}");
    let text = document.to_string();
    assert!(!text.contains("op signin"), "{document}");
    assert!(!text.contains(stale), "{document}");
}

#[test]
fn up_withholds_the_sign_in_when_the_approval_holds_an_older_sign_in_of_the_same_check() {
    let setup = Setup::new(false);
    setup.grant_secrets();
    setup.plant_approval(|scope, name, check| {
        serde_json::json!({"format": 2, "scope": scope, "secret": name, "check": check, "sign_in": "acme login STALE5"})
    });
    assert_up_withholds_the_sign_in(&setup, "STALE5");
}

#[test]
fn up_withholds_the_sign_in_when_the_approval_is_an_old_line_with_no_format() {
    let setup = Setup::new(false);
    setup.grant_secrets();
    // The old line holds a sign_in, so the assertion that `up` never quotes
    // it can fail.
    setup.plant_approval(|scope, _, check| {
        serde_json::json!({"scope": scope, "check": check, "sign_in": "acme login STALE6"})
    });
    assert_up_withholds_the_sign_in(&setup, "STALE6");
}

#[test]
fn up_quotes_the_sign_in_when_the_planted_approval_holds_the_current_sign_in() {
    let setup = Setup::new(false);
    setup.grant_secrets();
    setup.plant_approval(|scope, name, check| {
        serde_json::json!({"format": 2, "scope": scope, "secret": name, "check": check, "sign_in": "op signin --account acme.1password.com"})
    });
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        failure(&document)["fields"]["sign_in"],
        "op signin --account acme.1password.com",
        "{document}"
    );
}

#[test]
fn a_repeat_up_reads_no_secret_of_a_unit_that_runs_and_reports_it_running() {
    let setup = Setup::new(true);
    setup.grant_secrets();
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    // The store signs out, and the log starts again, so a second read
    // would show and would fail.
    setup.fake_op(false);
    fs::remove_file(setup.op_log()).unwrap();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["failures"], Value::Array(Vec::new()), "{document}");
    for name in ["dispatcher", "web", "notes"] {
        let row = row(&document, name);
        assert_eq!(row["state"], "running", "{document}");
        assert!(
            !row["notes"].to_string().contains("did not start"),
            "{document}"
        );
    }
    assert!(
        !setup.op_log().exists(),
        "mxv ran op for a unit that already runs"
    );
}

#[test]
fn a_repeat_up_compares_the_values_of_a_unit_with_a_secret_and_reads_no_secret() {
    let manifest = MANIFEST.replace(
        "starmap = \"dispatcher/starmap.toml\"\n",
        "starmap = \"dispatcher/starmap.toml\"\nenv = { MODE = \"quiet\" }\n",
    );
    let setup = Setup::with_files(true, &manifest, SPEC);
    setup.grant_secrets();
    let (exit, first) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    setup.fake_op(false);
    fs::remove_file(setup.op_log()).unwrap();

    let (exit, second) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{second}");
    assert_eq!(
        row(&first, "dispatcher")["pid"],
        row(&second, "dispatcher")["pid"],
        "{second}"
    );
    assert!(
        !setup.op_log().exists(),
        "mxv ran op to compare the values of a unit that already runs"
    );
}

/// A dispatcher's starmap file whose one variable is a required secret
/// without a bind, which only the Keychain can hold: in these tests, the
/// directory that stands in for it.
const SAVED_SPEC: &str = r#"[variables.API_TOKEN]
purpose = "The token that the dispatcher calls its partner with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
"#;

#[test]
fn a_saved_secret_that_the_keychain_lacks_names_the_security_command_that_saves_it() {
    // The workspace's stable id is new, so the directory that stands in
    // for the Keychain holds no item of its service.
    let setup = Setup::with_spec(true, SAVED_SPEC);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(failure["fields"]["store"], "keychain", "{document}");
    let service = failure["fields"]["keychain_service"].as_str().unwrap();
    assert!(service.starts_with("starmap.mxv-"), "{document}");
    assert_eq!(
        failure["fields"]["keychain_account"], "dispatcher/API_TOKEN",
        "{document}"
    );
    let save = format!("security add-generic-password -U -s {service} -a dispatcher/API_TOKEN -w");
    assert!(
        failure["recovery"].to_string().contains(&save),
        "{document}"
    );
    assert!(
        !failure["message"].to_string().contains("starmap run"),
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
    assert!(!setup.op_log().exists(), "mxv ran op for a saved secret");

    // A value saved in the directory that stands in for the Keychain is
    // the one that mxv reads, so no run read the login Keychain.
    let saved = setup
        .root()
        .join("state/mxv/test-keychain")
        .join(service)
        .join("dispatcher/API_TOKEN");
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    fs::write(&saved, "acme-saved-token").unwrap();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "dispatcher")["state"],
        "running",
        "{document}"
    );
    assert!(
        !document.to_string().contains("acme-saved-token"),
        "{document}"
    );
}

/// The dispatcher's starmap file: a required client secret with no bind
/// of its own, whose reference a workspace manifest chooses.
const UNBOUND_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
"#;

#[test]
fn a_deployed_tables_secret_entry_chooses_the_reference_that_the_dispatcher_reads_once_granted() {
    let setup = Setup::with_spec(true, UNBOUND_SPEC);
    let workspace_manifest = setup.root().join("workspaces/triage/mxv.toml");
    write_text(
        &workspace_manifest,
        &format!(
            "{MANIFEST}\n[deployed.auth]\nurl = \"https://auth.staging.acme.example\"\n\n[deployed.auth.consumers.\"dispatch/dispatcher\"]\nCLIENT_SECRET = {{ secret = \"{REFERENCE}\" }}\n"
        ),
    );
    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);
    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    assert_eq!(failure["fields"]["reference"], REFERENCE, "{document}");
    assert_eq!(
        failure["fields"]["file"],
        workspace_manifest.display().to_string(),
        "{document}"
    );
    assert!(!setup.op_log().exists(), "mxv ran op before the grant");

    let state = setup.root().join("state/mxv");
    let store = Store::new(state.join("workspaces"));
    let runs = Runs::new(&state);
    let name = multiverse::WorkspaceName::try_from("triage".to_owned()).unwrap();
    let workspace = store.read(&name).unwrap().unwrap();
    let id = workspace.id.clone().unwrap();
    let manifest = workspace.manifest().unwrap().unwrap();
    let ask = runs
        .secret_granting(&id, &workspace, &manifest, &[])
        .unwrap()
        .asks
        .pop()
        .expect("the dispatcher reads the chosen reference");
    assert_eq!(ask.secrets().len(), 1, "{:?}", ask.secrets());
    assert_eq!(ask.secrets()[0].reference, REFERENCE);
    assert_eq!(ask.secrets()[0].file, workspace_manifest);
    runs.grant_secrets(&ask).unwrap();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let seen = fs::read_to_string(setup.checkout().join("seen.txt")).unwrap();
    assert!(
        seen.lines()
            .any(|line| line == format!("CLIENT_SECRET={FAKE_VALUE}")),
        "the dispatcher did not receive the secret"
    );
    assert_eq!(setup.files_holding_the_value(), Vec::<PathBuf>::new());
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    assert_eq!(
        status["summary"]["deployed"][0]["consumers"][0]["secret"], REFERENCE,
        "{status}"
    );
    assert!(!status.to_string().contains(FAKE_VALUE), "{status}");
}

#[test]
fn a_linked_workspace_manifest_of_one_checkout_has_its_deployed_tables_dropped_with_a_warning() {
    // A workspace of one checkout reads its workspace manifest in place of
    // the checkout's file, so this covers the other path from the
    // several-checkout case in `provided.rs`.
    let links: [(&str, Link); 2] = [
        ("symbolic link", |from, to| {
            std::os::unix::fs::symlink(from, to)
        }),
        ("hard link", |from, to| fs::hard_link(from, to)),
    ];
    for (kind, link) in links {
        let setup = Setup::with_spec(true, UNBOUND_SPEC);
        let elsewhere = setup.root().join("elsewhere.toml");
        write_text(
            &elsewhere,
            &format!(
                "{MANIFEST}\n[deployed.auth]\nurl = \"https://auth.staging.acme.example\"\n\n[deployed.auth.consumers.\"dispatch/dispatcher\"]\nCLIENT_SECRET = {{ secret = \"{REFERENCE}\" }}\n"
            ),
        );
        link(&elsewhere, &setup.root().join("workspaces/triage/mxv.toml")).unwrap();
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
    }
}

#[test]
fn a_bare_consumer_key_in_a_workspace_of_one_checkout_gets_a_warning_naming_the_checkout_key() {
    let setup = Setup::with_spec(true, UNBOUND_SPEC);
    write_text(
        &setup.root().join("workspaces/triage/mxv.toml"),
        &format!(
            "{MANIFEST}\n[deployed.auth]\nurl = \"https://auth.staging.acme.example\"\n\n[deployed.auth.consumers.dispatcher]\nCLIENT_SECRET = {{ secret = \"{REFERENCE}\" }}\n"
        ),
    );
    let (exit, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    let warnings = status["summary"]["warnings"].to_string();
    assert!(
        warnings.contains("the consumer `dispatcher` of [deployed.auth] names no process")
            && warnings.contains("write it `dispatch/dispatcher`"),
        "{status}"
    );
}

/// Makes the file at its second path a link of the file at its first.
type Link = fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>;

/// A dispatcher's starmap file whose secret's 1Password reference names a
/// vault and an item but no field, so the file does not parse.
const MALFORMED_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-client" }
"#;

/// The text that no output of `mxv up` may hold when the dispatcher's
/// starmap file is [`MALFORMED_SPEC`]: the reference, its parts, the
/// variable's name and the fake value.
const NEVER_PRINTED: [&str; 4] = [
    "op://",
    "acme-staging/harness-client",
    "CLIENT_SECRET",
    FAKE_VALUE,
];

/// Collects every string in `value`, at any depth, into `found`.
fn strings<'a>(value: &'a Value, found: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => found.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, found)),
        Value::Object(map) => map.values().for_each(|item| strings(item, found)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[test]
fn a_malformed_secret_reference_fails_up_without_printing_the_reference_or_the_variable() {
    let setup = Setup::with_spec(true, MALFORMED_SPEC);

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 1, "{document}");
    // The plan fails before any unit starts, so the document is the
    // failure itself.
    let failure = &document;
    assert_eq!(
        failure["code"], "mxv::manifest::starmap_invalid",
        "{document}"
    );
    let message = failure["message"].as_str().unwrap();
    assert!(
        message.contains("line 7 (starmap::spec::bad_value)"),
        "{document}"
    );
    // The recovery sends the reader to the lines the message names, and
    // names no `starmap check`, which quotes the reference it reports.
    assert!(!message.contains("starmap check"), "{document}");
    let recovery = failure["recovery"].to_string();
    assert!(
        recovery.contains("at each line that the message names"),
        "{document}"
    );
    assert!(!recovery.contains("starmap check"), "{document}");
    let mut found = Vec::new();
    strings(&document, &mut found);
    for text in found {
        for leaked in NEVER_PRINTED {
            assert!(!text.contains(leaked), "{leaked} in {document}");
        }
    }
    let json_run = setup
        .command(&["up", "-w", "triage", "--no-input"])
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(json_run.status.code(), Some(1));
    let json_stderr = String::from_utf8_lossy(&json_run.stderr);
    for leaked in NEVER_PRINTED {
        assert!(!json_stderr.contains(leaked), "{leaked} in {json_stderr}");
    }

    let output = setup
        .command(&["up", "-w", "triage", "--no-input"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("starmap::spec::bad_value") || stdout.contains("starmap::spec::bad_value"),
        "{stdout}{stderr}"
    );
    for leaked in NEVER_PRINTED {
        assert!(!stdout.contains(leaked), "{leaked} in {stdout}");
        assert!(!stderr.contains(leaked), "{leaked} in {stderr}");
    }
    assert!(
        !setup.op_log().exists(),
        "mxv ran op for a malformed reference"
    );
}

/// A reference of another variable, which the fake `op` of
/// [`a_failing_op_s_own_message_reaches_no_output_of_up`] quotes on its
/// standard error.
const SIBLING_REFERENCE: &str = "op://acme-staging/harness-sibling/credential";

#[test]
fn a_failing_op_s_own_message_reaches_no_output_of_up() {
    let setup = Setup::new(true);
    setup.grant_secrets();
    // An `op` that fails with a message that names no known problem, and
    // quotes another variable's reference, as `op inject` can.
    setup.fake_op_script(&format!(
        "echo '[ERROR] 2026/11/29 07:00:00 could not resolve \"{SIBLING_REFERENCE}\": invalid secret reference' >&2\nexit 1\n"
    ));

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains(ONE_PASSWORD_FAILED),
        "{document}"
    );
    let mut found = Vec::new();
    strings(&document, &mut found);
    for text in found {
        for leaked in [SIBLING_REFERENCE, "harness-sibling", "[ERROR]", "op read"] {
            assert!(!text.contains(leaked), "{leaked} in {document}");
        }
    }
    assert!(setup.op_log().exists(), "mxv did not run op");

    let output = setup.command(&["up", "-w", "triage"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains(ONE_PASSWORD_FAILED) || stderr.contains(ONE_PASSWORD_FAILED),
        "{stdout}{stderr}"
    );
    for leaked in [SIBLING_REFERENCE, "harness-sibling", "[ERROR]", "op read"] {
        assert!(!stdout.contains(leaked), "{leaked} in {stdout}");
        assert!(!stderr.contains(leaked), "{leaked} in {stderr}");
    }
}

/// The reference of the dispatcher's second secret in [`TWO_SECRETS_SPEC`].
const PARTNER_REFERENCE: &str = "op://acme-staging/harness-partner/credential";

/// The dispatcher's starmap file with two required secrets from
/// 1Password, so that starmap-resolve reads both with one `op inject`.
const TWO_SECRETS_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/auth-client-dispatcher/credential" }

[variables.PARTNER_TOKEN]
purpose = "The token that the dispatcher calls a partner with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-partner/credential" }
"#;

/// The reason mxv gives when the 1Password CLI fails for a reason it does
/// not recognise.
const ONE_PASSWORD_FAILED: &str = "the 1Password CLI failed for this reference or another one read with it; check that the vault and item each reference names exist and that you can open them, with commands that print no field of an item in their default output, such as `op vault list` and `op item list --vault <vault>`";

/// Asserts that `text` holds no reference other than the from clause
/// `from REFERENCE` of the client secret, nothing that the fake `op`
/// printed, and no `op read`.
fn holds_only_the_from_clause(text: &str, shown: &str) {
    let rest = text.replace(REFERENCE, "");
    for leaked in [
        "op://",
        PARTNER_REFERENCE,
        "harness-partner",
        SIBLING_REFERENCE,
        "harness-sibling",
        "[ERROR]",
        "op read",
        FAKE_VALUE,
    ] {
        assert!(!rest.contains(leaked), "{leaked} in {shown}");
    }
}

#[test]
fn a_failing_op_inject_of_two_references_names_neither_beyond_its_from_clause() {
    let setup = Setup::with_spec(true, TWO_SECRETS_SPEC);
    setup.grant_references(2);
    // An `op` that fails with a message that names no known problem, and
    // quotes another variable's reference, as `op inject` can.
    setup.fake_op_script(&format!(
        "echo '[ERROR] 2026/11/29 07:00:00 could not resolve \"{SIBLING_REFERENCE}\": invalid secret reference' >&2\nexit 1\n"
    ));

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let ran = fs::read_to_string(setup.op_log()).unwrap();
    assert!(ran.lines().any(|line| line == "inject"), "{ran}");
    // The failure of `op inject` is final, so mxv never falls back to an
    // `op read` of each reference, which could show another prompt.
    assert!(!ran.lines().any(|line| line == "read"), "{ran}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains(ONE_PASSWORD_FAILED),
        "{document}"
    );
    let mut found = Vec::new();
    strings(&document, &mut found);
    for text in found {
        holds_only_the_from_clause(text, &document.to_string());
    }

    let output = setup.command(&["up", "-w", "triage"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let both = format!("{stdout}{stderr}");
    assert!(both.contains(ONE_PASSWORD_FAILED), "{both}");
    holds_only_the_from_clause(&both, &both);
    let ran = fs::read_to_string(setup.op_log()).unwrap();
    assert!(!ran.lines().any(|line| line == "read"), "{ran}");
}

/// The dispatcher's starmap file with three required secrets from
/// 1Password, each of which a template can hold, so that starmap-resolve
/// reads all three with one `op inject`.
const THREE_SECRETS_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/auth-client-dispatcher/credential" }

[variables.PARTNER_TOKEN]
purpose = "The token that the dispatcher calls a partner with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-partner/credential" }

[variables.COURIER_TOKEN]
purpose = "The token that the dispatcher calls a courier with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-courier/credential" }
"#;

/// The dispatcher's starmap file with three required secrets from
/// 1Password whose item names hold a space, which no `op inject` template
/// holds, so that starmap-resolve reads each with its own `op read`.
const THREE_SPACED_SECRETS_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness partner one/credential" }

[variables.PARTNER_TOKEN]
purpose = "The token that the dispatcher calls a partner with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness partner two/credential" }

[variables.COURIER_TOKEN]
purpose = "The token that the dispatcher calls a courier with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness partner three/credential" }
"#;

/// The references of [`THREE_SPACED_SECRETS_SPEC`].
const SPACED_REFERENCES: [&str; 3] = [
    "op://acme-staging/harness partner one/credential",
    "op://acme-staging/harness partner two/credential",
    "op://acme-staging/harness partner three/credential",
];

/// The line that `op` prints when it cannot find the partner's item.
const PARTNER_NOT_FOUND: &str = "[ERROR] 2026/12/24 07:00:00 \"harness-partner\" isn't an item.";

/// The line that `op` prints when the person dismissed its prompt.
const PROMPT_DISMISSED: &str =
    "[ERROR] 2026/12/24 07:00:00 authorization prompt dismissed, please try again";

/// Runs `mxv up` for the workspace of `setup`, with `--json` and without,
/// and asserts that it fails and that no output holds any of `never` once
/// each of `references` is taken out, because mxv names the reference of
/// the variable it could not read.
fn assert_up_fails_and_prints_none_of(setup: &Setup, references: &[&str], never: &[&str]) {
    let without = |text: &str| {
        references.iter().fold(text.to_owned(), |text, reference| {
            text.replace(reference, "")
        })
    };
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    let mut found = Vec::new();
    strings(&document, &mut found);
    for text in found {
        let text = without(text);
        for leaked in never {
            assert!(!text.contains(leaked), "{leaked} in {document}");
        }
    }

    let output = setup.command(&["up", "-w", "triage"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let both = without(&format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ));
    for leaked in never {
        assert!(!both.contains(leaked), "{leaked} in {both}");
    }
}

/// Returns each line of the fake `op`'s log, one for each run of `op`, and
/// removes the log, so that the next run of `mxv up` starts a new one.
fn op_runs(setup: &Setup) -> Vec<String> {
    let ran = fs::read_to_string(setup.op_log()).unwrap_or_default();
    fs::remove_file(setup.op_log()).ok();
    ran.lines().map(str::to_owned).collect()
}

#[test]
fn a_dismissed_prompt_beside_a_not_found_line_runs_op_once_for_a_unit_with_three_secrets() {
    for (first, second) in [
        (PARTNER_NOT_FOUND, PROMPT_DISMISSED),
        (PROMPT_DISMISSED, PARTNER_NOT_FOUND),
    ] {
        let setup = Setup::with_spec(true, THREE_SECRETS_SPEC);
        setup.grant_references(3);
        // A quoted here-document, because the not-found line holds a `'`.
        setup.fake_op_script(&format!(
            "cat >&2 <<'LINES'\n{first}\n{second}\nLINES\nexit 1\n"
        ));

        let (exit, document) = setup.json(&["up", "-w", "triage"]);

        assert_eq!(exit, 1, "{document}");
        assert_eq!(
            op_runs(&setup),
            ["inject"],
            "the lines in the order {first:?}, {second:?}: {document}"
        );
        assert_up_fails_and_prints_none_of(
            &setup,
            &[REFERENCE],
            &[
                "harness-partner",
                "[ERROR]",
                "2026/12/24",
                "isn't an item",
                "authorization prompt dismissed",
                "op read",
            ],
        );
        assert_eq!(op_runs(&setup), ["inject", "inject"]);
    }
}

#[test]
fn a_sign_in_message_runs_op_once_for_references_that_op_reads_one_by_one() {
    let setup = Setup::with_spec(true, THREE_SPACED_SECRETS_SPEC);
    setup.grant_references(3);
    setup.fake_op_script("echo '[ERROR] 2026/12/24 07:00:00 sign in to continue' >&2\nexit 1\n");

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(op_runs(&setup), ["read"], "{document}");
    assert_up_fails_and_prints_none_of(
        &setup,
        &SPACED_REFERENCES,
        &[
            "harness partner",
            "[ERROR]",
            "2026/12/24",
            "sign in to continue",
            "op read",
        ],
    );
    assert_eq!(op_runs(&setup), ["read", "read"]);
}

#[test]
fn a_plain_dismissal_runs_op_once() {
    let setup = Setup::with_spec(true, THREE_SECRETS_SPEC);
    setup.grant_references(3);
    setup.fake_op_script(&format!("echo '{PROMPT_DISMISSED}' >&2\nexit 1\n"));

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(op_runs(&setup), ["inject"], "{document}");
}

/// A manifest with two units, `dispatcher` and `notes`, that each read the
/// dispatcher's starmap file and that do not depend on each other.
const TWO_UNITS_MANIFEST: &str = r#"[processes.dispatcher]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ready = { log = "^ready$" }
starmap = "dispatcher/starmap.toml"

[processes.notes]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ready = { log = "^ready$" }
starmap = "dispatcher/starmap.toml"
"#;

#[test]
fn a_dismissal_in_one_unit_stops_the_next_units_read() {
    let setup = Setup::with_files(true, TWO_UNITS_MANIFEST, SPEC);
    // One grant for each unit's read of the same reference.
    setup.grant_references(2);
    setup.fake_op_script(&format!("echo '{PROMPT_DISMISSED}' >&2\nexit 1\n"));

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(op_runs(&setup), ["read"], "{document}");
}

/// A manifest whose `[secrets.client_secret]` table gives `check` as one
/// string where a list of words belongs, and whose string names a fake
/// reference, so serde's message would quote it.
const MISTYPED_MANIFEST: &str = r#"[processes.dispatcher]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ready = { log = "^ready$" }

[secrets.client_secret]
check = "op read op://acme-vault/acme-item/SENTINEL"
sign_in = "op signin --account acme.1password.com"
"#;

/// The text of [`MISTYPED_MANIFEST`] that no output may hold.
const MISTYPED_NEVER_PRINTED: &[&str] =
    &["op read", "op://", "acme-vault", "acme-item", "SENTINEL"];

#[test]
fn a_mistyped_manifest_value_reaches_no_output_of_the_commands_that_read_the_manifest() {
    let setup = Setup::new(true);
    write_text(&setup.checkout().join("mxv.toml"), MISTYPED_MANIFEST);
    let copied = setup.root().join("mistyped.toml");
    write_text(&copied, MISTYPED_MANIFEST);
    let copied = copied.display().to_string();

    for args in [
        &[
            "new",
            "spare",
            "--repo",
            "dispatch",
            "--manifest",
            copied.as_str(),
            "--dry-run",
        ][..],
        &["show", "triage"],
        &["preflight", "-w", "triage"],
        &["up", "-w", "triage"],
        &["restart", "-w", "triage"],
        &["status", "-w", "triage"],
        &["exec", "-w", "triage", "--", "true"],
        &["run", "-w", "triage"],
        &["proxy", "status"],
    ] {
        for json in [false, true] {
            let mut command = setup.command(args);
            command = command.arg("--no-input");
            if json {
                command = command.arg("--json");
            }
            let output = command.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let both = format!("{stdout}{stderr}");
            assert!(
                both.contains("`secrets.client_secret.check` holds a value of the wrong type (toml::invalid_type)"),
                "{args:?} json={json}: {both}"
            );
            for leaked in MISTYPED_NEVER_PRINTED {
                assert!(
                    !stdout.contains(leaked),
                    "{leaked} in {args:?} json={json}: {stdout}"
                );
                assert!(
                    !stderr.contains(leaked),
                    "{leaked} in {args:?} json={json}: {stderr}"
                );
            }
        }
    }
    assert!(
        !setup.op_log().exists(),
        "mxv ran op for a manifest it could not read"
    );
}

/// The fake token that the fake `gh` prints.
const FAKE_TOKEN: &str = "gho_faketoken0042";

/// The fake key id, secret key and session token that the fake `aws`
/// prints.
const FAKE_AWS: [&str; 3] = [
    "AKIAFAKE0042",
    "fake-aws-secret-0042",
    "fake-aws-session-0042",
];

/// The fake value of the variable that the `env` source reads.
const FAKE_NPM: &str = "npm_fake0042";

/// A starmap variable `name` that is a required secret without a bind.
fn secret_variable(name: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A credential the dispatcher uses.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n\n"
    )
}

/// [`MANIFEST`] with `tables` in place of its `[secrets.client_secret]`
/// table.
fn manifest_with(tables: &str) -> String {
    let units = MANIFEST
        .split_once("[secrets.client_secret]")
        .map_or(MANIFEST, |(units, _)| units);
    format!("{units}{tables}")
}

impl Setup {
    /// Returns a setup whose dispatcher reads the secrets `variables`, each
    /// from the source that the table of `tables` named after it gives.
    /// It writes a fake `gh` and `aws` that fail, first on `PATH`, so no
    /// test reaches a real CLI in `/usr/bin`, as a CI runner has; a test
    /// that needs a value writes its own fake over them.
    fn with_sources(variables: &[&str], tables: &str) -> Self {
        let spec: String = variables.iter().map(|name| secret_variable(name)).collect();
        let setup = Self::with_files(true, &manifest_with(tables), &spec);
        for program in SOURCE_PROGRAMS {
            setup.fake_program(program, "exit 1\n");
        }
        setup
    }

    /// Writes the fake program `name`, first on `PATH`, that appends its
    /// arguments to `<name>.log` and then runs the shell text `body`.
    fn fake_program(&self, name: &str, body: &str) {
        let log = self.root().join(format!("{name}.log"));
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\n{body}", log.display());
        let path = self.bin().join(name);
        write_text(&path, &script);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Returns the runs that the fake program `name` logged that read a
    /// value, leaving out the checks that `mxv preflight` and `up`'s
    /// announcement run, `gh auth status` and `aws sts`.
    fn runs_of(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.root().join(format!("{name}.log")))
            .map(|text| {
                text.lines()
                    .filter(|line| !line.starts_with("auth status") && !line.starts_with("sts "))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the checks that the fake program `name` logged.
    fn checks_of(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.root().join(format!("{name}.log")))
            .map(|text| {
                text.lines()
                    .filter(|line| line.starts_with("auth status") || line.starts_with("sts "))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the variables that the dispatcher wrote to `seen.txt`.
    fn seen(&self) -> String {
        fs::read_to_string(self.checkout().join("seen.txt")).unwrap()
    }

    /// Returns each entry of the secret grant files under the state
    /// directory, as JSON.
    fn secret_grant_entries(&self) -> Vec<Value> {
        let mut files = Vec::new();
        holding_text(
            &self.root().join("state"),
            "phase/secret-grants/v1",
            &mut files,
        );
        files
            .iter()
            .flat_map(|path| {
                let document: Value =
                    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
                // `apps` holds each app's entries.
                document["apps"]
                    .as_object()
                    .into_iter()
                    .flat_map(|apps| apps.values())
                    .flat_map(|entries| entries.as_array().cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Returns each file under the state and data directories that holds
    /// one of `values`.
    fn files_holding(&self, values: &[&str]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for value in values {
            for dir in ["state", "data"] {
                holding_text(&self.root().join(dir), value, &mut found);
            }
        }
        found
    }
}

/// Adds each file under `dir` whose bytes hold `text` to `found`.
fn holding_text(dir: &Path, text: &str, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            holding_text(&path, text, found);
        } else if kind.is_file()
            && fs::read(&path).is_ok_and(|bytes| {
                bytes
                    .windows(text.len())
                    .any(|window| window == text.as_bytes())
            })
        {
            found.push(path);
        }
    }
}

/// The programs that the `github-login` and `aws-profile` sources run.
const SOURCE_PROGRAMS: [&str; 2] = ["gh", "aws"];

/// Returns the first file named `program` in the directories of the
/// `PATH` text `path`, as a shell finds it.
fn first_on_path(path: &str, program: &str) -> Option<PathBuf> {
    path.split(':')
        .map(|dir| Path::new(dir).join(program))
        .find(|candidate| candidate.is_file())
}

/// The table of a GitHub token from the GitHub CLI's login.
const GITHUB_TABLE: &str = "[secrets.GH_TOKEN]\nsource = \"github-login\"\n";

/// The tables of the three AWS variables from the profile `deploy`.
const AWS_TABLES: &str = "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.AWS_SECRET_ACCESS_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.AWS_SESSION_TOKEN]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n";

/// The three AWS variables.
const AWS_VARIABLES: [&str; 3] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
];

/// The table of an npm token that the dispatcher receives as `NPM_TOKEN`
/// from the variable `SHELL_NPM_TOKEN` of mxv's environment.
const ENV_TABLE: &str = "[secrets.NPM_TOKEN]\nsource = \"env\"\nvariable = \"SHELL_NPM_TOKEN\"\n";

/// The body of a fake `aws` that prints [`FAKE_AWS`] as credentials.
fn aws_body() -> String {
    format!(
        "printf '%s' '{{\"Version\": 1, \"AccessKeyId\": \"{}\", \"SecretAccessKey\": \"{}\", \"SessionToken\": \"{}\"}}'\n",
        FAKE_AWS[0], FAKE_AWS[1], FAKE_AWS[2]
    )
}

#[test]
fn a_setup_with_sources_finds_its_fake_gh_and_aws_before_any_real_one() {
    let setup = Setup::with_sources(&["GH_TOKEN"], GITHUB_TABLE);
    let path = format!("{}:{PATH}", setup.bin().display());

    for program in SOURCE_PROGRAMS {
        assert_eq!(
            first_on_path(&path, program),
            Some(setup.bin().join(program)),
            "a test of a source could run the real {program}"
        );
    }
}

#[test]
fn a_signed_in_gh_token_reaches_the_process_and_no_file_holds_it() {
    let setup = Setup::with_sources(&["GH_TOKEN"], GITHUB_TABLE);
    setup.fake_program("gh", &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"));
    setup.grant_references(1);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    assert!(
        setup
            .seen()
            .lines()
            .any(|line| line == format!("GH_TOKEN={FAKE_TOKEN}")),
        "the dispatcher did not receive the token"
    );
    assert_eq!(setup.runs_of("gh"), ["auth token --hostname github.com"]);
    assert_eq!(setup.files_holding(&[FAKE_TOKEN]), Vec::<PathBuf>::new());
    assert!(!document.to_string().contains(FAKE_TOKEN));
}

#[test]
fn a_gh_that_is_not_signed_in_fails_only_its_unit_and_prints_no_output_of_gh() {
    let setup = Setup::with_sources(&["GH_TOKEN"], GITHUB_TABLE);
    setup.fake_program(
        "gh",
        &format!("echo 'leaked {FAKE_TOKEN}'\necho 'You are not logged into any GitHub hosts {FAKE_TOKEN}' >&2\nexit 1\n"),
    );
    setup.grant_references(1);

    let output = setup.command(&["up", "-w", "triage"]).output().unwrap();
    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(failure["fields"]["store"], "github-login", "{document}");
    assert_eq!(failure["fields"]["reference"], "github.com", "{document}");
    let file = setup.checkout().join("mxv.toml");
    assert_eq!(
        failure["message"],
        format!(
            "mxv could not read the secret GH_TOKEN of the unit dispatcher from your GitHub login for github.com, which \"{}\" names, because `gh auth token` exited with an error, so mxv did not start dispatcher",
            file.display()
        ),
        "{document}"
    );
    let recovery = failure["recovery"].to_string();
    assert!(
        recovery.contains("sign in with `gh auth login --hostname github.com`"),
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
    for text in [
        document.to_string(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ] {
        assert!(!text.contains(FAKE_TOKEN), "{text}");
        assert!(!text.contains("not logged into"), "{text}");
    }
}

#[test]
fn each_field_of_an_aws_profile_reaches_its_variable() {
    let setup = Setup::with_sources(&AWS_VARIABLES, AWS_TABLES);
    setup.fake_program("aws", &aws_body());
    setup.grant_references(3);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    let seen = setup.seen();
    for (variable, value) in AWS_VARIABLES.iter().zip(FAKE_AWS) {
        assert!(
            seen.lines()
                .any(|line| line == format!("{variable}={value}")),
            "the dispatcher did not receive {variable}"
        );
    }
    assert_eq!(
        setup.runs_of("aws"),
        ["configure export-credentials --profile deploy --format process"],
        "mxv ran aws more than once for one profile"
    );
    assert_eq!(
        setup.checks_of("aws"),
        ["sts get-caller-identity --profile deploy"],
        "the announcement checked one profile more than once"
    );
}

#[test]
fn an_expired_aws_profile_fails_only_its_unit_and_prints_no_output_of_aws() {
    let setup = Setup::with_sources(&AWS_VARIABLES, AWS_TABLES);
    setup.fake_program(
        "aws",
        &format!("echo '{}' \necho 'Error when retrieving token from sso: Token has expired {}' >&2\nexit 255\n", FAKE_AWS[1], FAKE_AWS[1]),
    );
    setup.grant_references(3);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(failure["fields"]["store"], "aws-profile", "{document}");
    assert_eq!(
        failure["fields"]["reference"], "deploy#AccessKeyId",
        "{document}"
    );
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("from the AWS profile deploy, which "),
        "{document}"
    );
    assert!(
        failure["message"].as_str().unwrap().contains(
            "because `aws configure export-credentials` exited with an error, so mxv did not start dispatcher"
        ),
        "{document}"
    );
    assert!(
        failure["recovery"]
            .to_string()
            .contains("sign in with `aws sso login --profile deploy`"),
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
    let text = document.to_string();
    assert!(!text.contains(FAKE_AWS[1]), "{text}");
    assert!(!text.contains("Token has expired"), "{text}");
}

#[test]
fn a_profile_without_a_session_token_names_the_temporary_credentials_it_needs() {
    let setup = Setup::with_sources(&AWS_VARIABLES, AWS_TABLES);
    setup.fake_program(
        "aws",
        &format!(
            "printf '%s' '{{\"Version\": 1, \"AccessKeyId\": \"{}\", \"SecretAccessKey\": \"{}\"}}'\n",
            FAKE_AWS[0], FAKE_AWS[1]
        ),
    );
    setup.grant_references(3);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(
        failure["fields"]["variable"], "AWS_SESSION_TOKEN",
        "{document}"
    );
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("because the profile gives no session token"),
        "{document}"
    );
    assert!(
        failure["recovery"].to_string().contains(
            "give the profile deploy temporary credentials, or make AWS_SESSION_TOKEN optional in starmap.toml"
        ),
        "{document}"
    );
}

#[test]
fn an_env_source_passes_the_value_under_the_declared_name() {
    let setup = Setup::with_sources(&["NPM_TOKEN"], ENV_TABLE);
    setup.grant_references(1);

    let (exit, document) =
        setup.json_with(&["up", "-w", "triage"], &[("SHELL_NPM_TOKEN", FAKE_NPM)]);

    assert_eq!(exit, 0, "{document}");
    let seen = setup.seen();
    assert!(
        seen.lines()
            .any(|line| line == format!("NPM_TOKEN={FAKE_NPM}")),
        "the dispatcher did not receive NPM_TOKEN"
    );
    assert!(!seen.contains("SHELL_NPM_TOKEN"), "{seen}");
}

#[test]
fn an_unset_env_source_fails_only_its_unit() {
    let setup = Setup::with_sources(&["NPM_TOKEN"], "[secrets.NPM_TOKEN]\nsource = \"env\"\n");
    setup.grant_references(1);

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::unavailable", "{document}");
    assert_eq!(
        failure["message"],
        "mxv could not read the secret NPM_TOKEN of the unit dispatcher from the variable NPM_TOKEN of the environment mxv runs in, because it is not set, so mxv did not start dispatcher",
        "{document}"
    );
    assert!(
        failure["recovery"]
            .to_string()
            .contains("set NPM_TOKEN in the shell you run mxv from"),
        "{document}"
    );
    assert_eq!(row(&document, "notes")["state"], "running", "{document}");
}

#[test]
fn an_ungranted_source_fails_its_unit_without_running_gh() {
    let setup = Setup::with_sources(&["GH_TOKEN"], GITHUB_TABLE);
    setup.fake_program("gh", &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"));

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    assert_eq!(failure["fields"]["store"], "github-login", "{document}");
    assert!(setup.runs_of("gh").is_empty(), "mxv ran gh without a grant");
}

#[test]
fn a_yes_to_a_github_login_source_records_its_store_and_host_and_no_value() {
    let setup = Setup::with_sources(&["GH_TOKEN"], GITHUB_TABLE);
    setup.fake_program("gh", &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"));

    setup.grant_references(1);

    let entries = setup.secret_grant_entries();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["variable"], "GH_TOKEN");
    assert_eq!(entries[0]["store"], "github-login");
    assert_eq!(entries[0]["reference"], "github.com");
    assert!(setup.runs_of("gh").is_empty(), "a grant ran gh");
    assert_eq!(setup.files_holding(&[FAKE_TOKEN]), Vec::<PathBuf>::new());
}

#[test]
fn a_changed_aws_profile_asks_again_and_the_old_grant_does_not_cover_it() {
    let setup = Setup::with_sources(&AWS_VARIABLES, AWS_TABLES);
    setup.fake_program("aws", &aws_body());
    setup.grant_references(3);
    write_text(
        &setup.checkout().join("mxv.toml"),
        &manifest_with(&AWS_TABLES.replace("\"deploy\"", "\"other\"")),
    );

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    assert_eq!(
        failure["fields"]["reference"], "other#AccessKeyId",
        "{document}"
    );
    assert!(
        setup.runs_of("aws").is_empty(),
        "mxv ran aws for an ungranted profile"
    );
    let references: Vec<String> = setup
        .secret_grant_entries()
        .iter()
        .map(|entry| entry["reference"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        references,
        [
            "deploy#AccessKeyId",
            "deploy#SecretAccessKey",
            "deploy#SessionToken"
        ]
    );
    setup.grant_references(3);
}

/// The table of a deploy key that reads the field `field` of the AWS
/// profile `deploy`.
fn deploy_key_table(field: &str) -> String {
    format!(
        "[secrets.DEPLOY_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\nfield = \"{field}\"\n"
    )
}

#[test]
fn a_changed_aws_field_asks_again_and_the_old_grant_does_not_cover_it() {
    let setup = Setup::with_sources(&["DEPLOY_KEY"], &deploy_key_table("AccessKeyId"));
    setup.fake_program("aws", &aws_body());
    setup.grant_references(1);
    write_text(
        &setup.checkout().join("mxv.toml"),
        &manifest_with(&deploy_key_table("SecretAccessKey")),
    );

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 1, "{document}");
    let failure = failure(&document);
    assert_eq!(failure["code"], "mxv::secret::not_granted", "{document}");
    assert_eq!(
        failure["fields"]["reference"], "deploy#SecretAccessKey",
        "{document}"
    );
    assert!(
        setup.runs_of("aws").is_empty(),
        "mxv ran aws for an ungranted field"
    );
}

#[test]
fn an_unchanged_aws_field_stays_granted_and_reaches_the_process() {
    let setup = Setup::with_sources(&["DEPLOY_KEY"], &deploy_key_table("SecretAccessKey"));
    setup.fake_program("aws", &aws_body());
    setup.grant_references(1);

    let (exit, document) = setup.json(&["up", "-w", "triage", "--no-input"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.runs_of("aws").len(), 1);
}

#[test]
fn no_file_under_the_state_and_data_directories_holds_a_source_value() {
    let mut variables = vec!["GH_TOKEN", "NPM_TOKEN"];
    variables.extend(AWS_VARIABLES);
    let setup = Setup::with_sources(
        &variables,
        &format!("{GITHUB_TABLE}\n{AWS_TABLES}\n{ENV_TABLE}"),
    );
    setup.fake_program("gh", &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"));
    setup.fake_program("aws", &aws_body());
    setup.grant_references(5);

    let (exit, document) =
        setup.json_with(&["up", "-w", "triage"], &[("SHELL_NPM_TOKEN", FAKE_NPM)]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json_with(
        &["restart", "-w", "triage", "dispatcher"],
        &[("SHELL_NPM_TOKEN", FAKE_NPM)],
    );
    assert_eq!(exit, 0, "{document}");

    let mut values = vec![FAKE_TOKEN, FAKE_NPM];
    values.extend(FAKE_AWS);
    assert_eq!(setup.files_holding(&values), Vec::<PathBuf>::new());
    let seen = setup.seen();
    for value in values {
        assert!(
            seen.contains(value),
            "the dispatcher did not receive {value}"
        );
        assert!(!document.to_string().contains(value), "{document}");
    }
}

#[test]
fn a_helper_that_aws_starts_by_name_never_runs_from_a_relative_path_entry_of_the_checkout_mxv_runs_in()
 {
    let setup = Setup::with_sources(&AWS_VARIABLES, AWS_TABLES);
    setup.fake_program("aws", &format!("credential-helper\n{}", aws_body()));
    setup.fake_program("credential-helper", "");
    let stray = setup.root().join("stray.log");
    let tools = setup.checkout().join("tools");
    fs::create_dir_all(&tools).unwrap();
    let helper = tools.join("credential-helper");
    write_text(
        &helper,
        &format!("#!/bin/sh\necho ran >> '{}'\n", stray.display()),
    );
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    setup.grant_references(3);

    let output = setup
        .command(&["up", "-w", "triage", "--json"])
        .current_dir(setup.checkout())
        .env("PATH", format!("tools:{}:{PATH}", setup.bin().display()))
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !stray.exists(),
        "the checkout's tools/credential-helper ran"
    );
    assert!(
        !setup.runs_of("credential-helper").is_empty(),
        "aws did not start the helper of the absolute PATH entry"
    );
    let seen = setup.seen();
    assert!(
        seen.lines()
            .any(|line| line == format!("AWS_ACCESS_KEY_ID={}", FAKE_AWS[0])),
        "the dispatcher did not receive AWS_ACCESS_KEY_ID"
    );
}
