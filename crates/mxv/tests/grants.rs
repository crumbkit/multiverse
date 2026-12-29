//! The end-to-end tests of `mxv grant` and `mxv revoke`, which run the built
//! binary without a terminal, as an agent runs it.
//!
//! No test here can answer the grant question, because it is asked only at
//! a terminal and no flag answers it. A test that needs a grant writes it
//! through the library with `support/grants.rs`, as a person's yes would.
//! The unit tests in `src/grants/tests.rs` answer the question.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
#[expect(
    dead_code,
    reason = "the tests grant every workspace through grant_all, never through before"
)]
mod grants;
#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

/// How long a run may take before the test fails.
const DEADLINE: Duration = Duration::from_secs(60);

/// The reference of the secret that [`SECRET_SPEC`] binds.
const REFERENCE: &str = "op://acme-staging/api-web/credential";

/// The fake value that the fake `op` gives for [`REFERENCE`].
const FAKE_VALUE: &str = "fake-api-web-secret-0042";

/// A starmap file with one required secret from 1Password.
const SECRET_SPEC: &str = r#"[variables.API_SECRET]
purpose = "The secret that the unit signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/api-web/credential" }
"#;

/// A unit that runs outside the sandbox until it is stopped.
const IDLE: &str = "[processes.idle]\nargv = [\"sleep\", \"60\"]\n";

/// A temporary directory with a repository `app` and the workspaces
/// `triage` and `triage-2` of it, whose checkouts declare [`IDLE`].
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self::empty();
        repository(&setup.root());
        for name in ["triage", "triage-2"] {
            let (exit, document) = setup.json(&["new", name, "--repo", "app", "--no-sweep"]);
            assert_eq!(exit, 0, "{document}");
            fs::write(
                setup.root().join("mxv").join(name).join("app/mxv.toml"),
                IDLE,
            )
            .unwrap();
        }
        setup
    }

    /// Returns a temporary directory with no repository and no workspace.
    fn empty() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// Makes the repositories `repos/x/app` and `repos/y/app`, each a
    /// clone of a bare origin of its own with one commit on `main`.
    fn two_repositories(&self) {
        for name in ["x", "y"] {
            let root = self.root().join("repos").join(name);
            fs::create_dir_all(&root).unwrap();
            repository(&root);
        }
    }

    /// Returns the path of the repository `name`, `x` or `y`, that
    /// [`Setup::two_repositories`] made.
    fn repo(&self, name: &str) -> String {
        self.root()
            .join("repos")
            .join(name)
            .join("app")
            .display()
            .to_string()
    }

    /// Makes the workspace `name` of the repository `x` in the folder
    /// `x_folder` and `y` in `y_folder`, and writes into each checkout an
    /// `mxv.toml` whose unit `api` runs outside the sandbox.
    fn swapped(&self, name: &str, x_folder: &str, y_folder: &str) {
        let (x, y) = (self.repo("x"), self.repo("y"));
        let (exit, document) = self.json(&[
            "new",
            name,
            "--repo",
            &x,
            "--as",
            x_folder,
            "--repo",
            &y,
            "--as",
            y_folder,
            "--no-sweep",
        ]);
        assert_eq!(exit, 0, "{document}");
        for folder in [x_folder, y_folder] {
            fs::write(
                self.root()
                    .join("mxv")
                    .join(name)
                    .join(folder)
                    .join("mxv.toml"),
                "[processes.api]\nargv = [\"sleep\", \"60\"]\n",
            )
            .unwrap();
        }
    }

    /// Writes into the checkout `folder` of the workspace `name` an
    /// `mxv.toml` that declares the units `units`, each running outside the
    /// sandbox.
    fn declare(&self, name: &str, folder: &str, units: &[&str]) {
        let manifest: String = units
            .iter()
            .map(|unit| format!("[processes.{unit}]\nargv = [\"sleep\", \"60\"]\n"))
            .collect();
        fs::write(
            self.root()
                .join("mxv")
                .join(name)
                .join(folder)
                .join("mxv.toml"),
            manifest,
        )
        .unwrap();
    }

    /// Writes into the checkout `folder` of the workspace `name` an
    /// `mxv.toml` that declares the units `units`, each running outside the
    /// sandbox, and the unit `secret`, which reads [`SECRET_SPEC`].
    fn declare_secret(&self, name: &str, folder: &str, units: &[&str], secret: &str) {
        self.declare(name, folder, units);
        let checkout = self.root().join("mxv").join(name).join(folder);
        let mut manifest = fs::read_to_string(checkout.join("mxv.toml")).unwrap();
        manifest.push_str(&format!(
            "[processes.{secret}]\nargv = [\"sleep\", \"60\"]\nstarmap = \"secret.toml\"\n"
        ));
        fs::write(checkout.join("mxv.toml"), manifest).unwrap();
        fs::write(checkout.join("secret.toml"), SECRET_SPEC).unwrap();
    }

    /// Writes the fake `op` into [`Setup::bin`]. `op inject` replaces the
    /// placeholder of [`REFERENCE`] in its standard input with
    /// [`FAKE_VALUE`], and `op read` prints it.
    fn fake_op(&self) {
        let op = self.bin().join("op");
        fs::create_dir_all(self.bin()).unwrap();
        fs::write(
            &op,
            format!(
                "#!/bin/sh\ncase \"$1\" in\n  inject) sed -e 's#{{{{ {REFERENCE} }}}}#{FAKE_VALUE}#g' ;;\n  read) printf '%s' '{FAKE_VALUE}' ;;\n  *) exit 2 ;;\nesac\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&op, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// Writes an `op` into [`Setup::bin`] that leaves the file
    /// [`Setup::op_ran`] and gives no value.
    fn recording_op(&self) {
        let op = self.bin().join("op");
        fs::create_dir_all(self.bin()).unwrap();
        let ran = self.op_ran();
        fs::write(&op, format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display())).unwrap();
        fs::set_permissions(&op, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// The file that the `op` of [`Setup::recording_op`] leaves.
    fn op_ran(&self) -> PathBuf {
        self.root().join("op-ran")
    }

    /// Returns the setup whose workspaces `triage` and `triage-2` declare the
    /// unit `api-web`, which reads [`SECRET_SPEC`], with every permission
    /// granted and no secret, and an `op` that records that it ran.
    fn waiting_for_a_secret() -> Self {
        let setup = Self::new();
        setup.recording_op();
        for name in ["triage", "triage-2"] {
            setup.declare_secret(name, "app", &["idle"], "api-web");
        }
        grants::grant_all(&setup.state());
        setup
    }

    /// Grants every secret reference that the workspace `name` reads, as a
    /// person's yes would.
    fn grant_secrets(&self, name: &str) {
        let state = self.state();
        let store = multiverse::Store::new(state.join("workspaces"));
        let runs = multiverse::Runs::new(&state);
        let name = multiverse::WorkspaceName::try_from(name.to_owned()).unwrap();
        let workspace = store.read(&name).unwrap().unwrap();
        let id = workspace.id.clone().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap();
        let asks = runs
            .secret_granting(&id, &workspace, &manifest, &[])
            .unwrap()
            .unwrap();
        assert!(
            !asks.is_empty(),
            "a unit reads a reference that no person granted"
        );
        for ask in asks {
            runs.grant_secrets(&ask).unwrap();
        }
    }

    /// The directory of the fake `op`, first on `PATH`.
    fn bin(&self) -> PathBuf {
        self.root().join("bin")
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn state(&self) -> PathBuf {
        self.root().join("state/mxv")
    }

    /// Returns the grant files, permission and secret, that phase holds.
    fn grant_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.state().join("phase/grants")) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        files.sort();
        files
    }

    /// Grants what every workspace asks for, as a person's yes would, and
    /// plants a secret grant beside the permission grant.
    fn granted(&self) {
        grants::grant_all(&self.state());
        let files = self.grant_files();
        assert_eq!(files.len(), 1, "{files:?}");
        let grant: Value = serde_json::from_str(&fs::read_to_string(&files[0]).unwrap()).unwrap();
        let secrets = serde_json::json!({
            "schema": "phase/secret-grants/v1",
            "paths": grant["paths"],
            "apps": {},
        });
        fs::write(files[0].with_extension("secrets.json"), secrets.to_string()).unwrap();
    }

    /// Runs `mxv` with `args` and `--json`, with standard input from a
    /// pipe, and returns the exit code and the document that it printed.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let root = self.root();
        let at = |name: &str| root.join(name).display().to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(&root)
            .env_clear()
            .env("HOME", at("home"))
            .env("PATH", format!("{}:{PATH}", self.bin().display()))
            .env("MXV_ROOT", at("mxv"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_STATE_HOME", at("state"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_CACHE_HOME", at("cache"));
        for (name, value) in GIT_ENV {
            command = command.env(name, value);
        }
        let output = command
            .args(args)
            .arg("--json")
            .timeout(DEADLINE)
            .output()
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?}: {error}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }
}

/// Returns the paths of `files`, for an assertion's message.
fn shown(files: &[PathBuf]) -> Vec<&Path> {
    files.iter().map(PathBuf::as_path).collect()
}

#[test]
fn grant_list_names_each_waiting_repository_once_with_its_workspaces_and_writes_nothing() {
    let setup = Setup::new();

    let (exit, document) = setup.json(&["grant", "--list"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["schema"], "mxv/grant-list/v1", "{document}");
    let repositories = document["data"]["repositories"].as_array().unwrap();
    assert_eq!(repositories.len(), 1, "{document}");
    assert_eq!(repositories[0]["repository"], "app");
    assert_eq!(
        repositories[0]["workspaces"],
        serde_json::json!(["triage", "triage-2"])
    );
    assert_eq!(document["data"]["granted"], false);
    assert!(
        setup.grant_files().is_empty(),
        "{:?}",
        shown(&setup.grant_files())
    );
}

#[test]
fn grant_without_a_terminal_refuses_names_the_waiting_repositories_and_writes_nothing() {
    let setup = Setup::new();

    let (exit, document) = setup.json(&["grant", "--all"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::permissions::not_granted");
    assert_eq!(
        document["recovery"]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv grant --all"}),
        "{document}"
    );
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("1 repository waits: \"app\""), "{message}");
    assert!(
        setup.grant_files().is_empty(),
        "{:?}",
        shown(&setup.grant_files())
    );
}

#[test]
fn grant_list_names_the_secret_that_up_refuses() {
    let setup = Setup::waiting_for_a_secret();

    let (up, refused) = setup.json(&["up", "-w", "triage", "--no-input"]);
    // The unit without a secret started, which the test stops.
    let (down, stopped) = setup.json(&["down", "-w", "triage"]);
    let (listed, list) = setup.json(&["grant", "--list"]);

    assert_eq!(up, 1, "{refused}");
    assert_eq!(down, 0, "{stopped}");
    let failures = refused["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{refused}");
    assert_eq!(failures[0]["code"], "mxv::secret::not_granted", "{refused}");
    assert_eq!(listed, 0, "{list}");
    let repositories = list["data"]["repositories"].as_array().unwrap();
    assert_eq!(repositories.len(), 1, "{list}");
    assert_eq!(repositories[0]["asks"], serde_json::json!([]), "{list}");
    let secrets = repositories[0]["secrets"].as_array().unwrap();
    assert_eq!(secrets.len(), 1, "{list}");
    for field in ["unit", "variable", "store", "reference", "file"] {
        assert_eq!(
            secrets[0][field], failures[0]["fields"][field],
            "{field}: {list}"
        );
    }
    assert_eq!(secrets[0]["required"], true, "{list}");
    assert!(!setup.op_ran().exists(), "mxv ran op before a grant");
}

#[test]
fn a_secret_that_up_refuses_offers_mxv_grant_list_beside_the_terminal_step() {
    let setup = Setup::waiting_for_a_secret();

    let (_, refused) = setup.json(&["up", "-w", "triage", "--no-input"]);
    let (down, stopped) = setup.json(&["down", "-w", "triage"]);

    assert_eq!(down, 0, "{stopped}");
    let failure = &refused["failures"][0];
    assert_eq!(failure["recovery"]["then"]["kind"], "terminal", "{refused}");
    assert_eq!(
        failure["alternatives"][0]["call"], "mxv grant --list",
        "{refused}"
    );
}

#[test]
fn grant_without_a_terminal_and_only_secrets_waiting_is_secret_not_granted() {
    let setup = Setup::waiting_for_a_secret();
    let before = setup.grant_files();

    for (args, call) in [
        (["grant", "--all"].as_slice(), "mxv grant --all"),
        (&["grant", "triage"], "mxv grant triage"),
        (&["grant", "--all", "--no-input"], "mxv grant --all"),
    ] {
        let (exit, document) = setup.json(args);

        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], "mxv::secret::not_granted", "{document}");
        assert_eq!(
            document["message"],
            "only a person at a terminal can grant secrets, and 1 repository waits: \"app\"",
            "{document}"
        );
        assert_eq!(
            document["recovery"]["then"],
            serde_json::json!({"kind": "terminal", "call": call}),
            "{document}"
        );
    }
    assert_eq!(setup.grant_files(), before);
    assert!(!setup.op_ran().exists(), "mxv grant ran op");
}

#[test]
fn no_flag_or_variable_answers_the_question_about_secrets() {
    let setup = Setup::waiting_for_a_secret();
    let before = setup.grant_files();

    let (exit, document) = setup.json(&["grant", "--all", "--yes"]);

    assert_eq!(exit, 2, "{document}");
    assert_eq!(document["code"], "mxv::cli::usage", "{document}");
    assert_eq!(setup.grant_files(), before);
}

#[test]
fn a_second_workspace_of_the_same_repositories_waits_for_nothing() {
    let setup = Setup::waiting_for_a_secret();
    setup.grant_secrets("triage");

    let (exit, list) = setup.json(&["grant", "--list"]);

    assert_eq!(exit, 0, "{list}");
    assert_eq!(
        list["data"]["repositories"],
        serde_json::json!([]),
        "{list}"
    );
    assert_eq!(list["data"]["skipped"], serde_json::json!([]), "{list}");
}

#[test]
fn up_refusal_offers_mxv_grant_list_beside_the_terminal_step() {
    let setup = Setup::new();

    let (exit, document) = setup.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::permissions::not_granted");
    let alternatives = document["alternatives"].as_array().unwrap();
    assert!(
        alternatives
            .iter()
            .any(|alternative| alternative["call"] == "mxv grant --list"),
        "{document}"
    );
}

#[test]
fn revoke_without_a_terminal_or_yes_refuses_and_keeps_the_grant() {
    let setup = Setup::new();
    setup.granted();
    let before = setup.grant_files();

    let (exit, document) = setup.json(&["revoke", "triage"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert_eq!(setup.grant_files(), before);
}

#[test]
fn revoke_with_yes_removes_both_files_and_the_next_up_asks_again() {
    let setup = Setup::new();
    setup.granted();
    assert_eq!(setup.grant_files().len(), 2);

    let (exit, document) = setup.json(&["revoke", "triage", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    let revoked = &document["data"]["repositories"][0];
    assert_eq!(revoked["repository"], "app", "{document}");
    assert_eq!(revoked["permissions"], true, "{document}");
    assert_eq!(revoked["secrets"], true, "{document}");
    assert!(
        setup.grant_files().is_empty(),
        "{:?}",
        shown(&setup.grant_files())
    );
    let (up, refused) = setup.json(&["up", "-w", "triage-2"]);
    assert_eq!(up, 1, "{refused}");
    assert_eq!(refused["code"], "mxv::permissions::not_granted");
}

#[test]
fn revoke_of_a_repository_without_a_grant_revokes_nothing_and_succeeds() {
    let setup = Setup::new();

    let (exit, document) = setup.json(&["revoke", "triage", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    let revoked = &document["data"]["repositories"][0];
    assert_eq!(revoked["permissions"], false, "{document}");
    assert_eq!(revoked["secrets"], false, "{document}");
}

#[test]
fn revoke_of_a_repository_without_a_grant_asks_nothing_and_succeeds_without_a_terminal_or_yes() {
    let setup = Setup::new();

    let (exit, document) = setup.json(&["revoke", "triage"]);

    assert_eq!(exit, 0, "{document}");
    let revoked = &document["data"]["repositories"][0];
    assert_eq!(revoked["repository"], "app", "{document}");
    assert_eq!(revoked["permissions"], false, "{document}");
    assert_eq!(revoked["secrets"], false, "{document}");
    assert!(setup.grant_files().is_empty());
}

#[test]
fn grant_of_a_selection_where_nothing_waits_reports_nothing_granted() {
    let setup = Setup::new();
    setup.granted();

    let (exit, document) = setup.json(&["grant", "--all"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["granted"], false, "{document}");
    assert_eq!(
        document["data"]["repositories"],
        serde_json::json!([]),
        "{document}"
    );
}

#[test]
fn a_revoked_repository_keeps_its_running_units_and_the_next_up_asks_again() {
    let setup = Setup::new();
    setup.granted();
    let (up, started) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(up, 0, "{started}");

    let (exit, document) = setup.json(&["revoke", "triage", "--yes"]);
    let (_, status) = setup.json(&["status", "-w", "triage"]);
    let (again, refused) = setup.json(&["up", "-w", "triage"]);
    let (down, stopped) = setup.json(&["down", "-w", "triage"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert_eq!(again, 1, "{refused}");
    assert_eq!(refused["code"], "mxv::permissions::not_granted");
    assert_eq!(down, 0, "{stopped}");
}

#[test]
fn up_in_a_workspace_of_the_same_repositories_in_other_folders_asks_nothing() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.swapped("first", "auth", "web");
    grants::grant_all(&setup.state());
    let before = setup.grant_files();
    setup.swapped("second", "web", "auth");

    let (exit, document) = setup.json(&["up", "-w", "second"]);
    let (down, stopped) = setup.json(&["down", "-w", "second"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(down, 0, "{stopped}");
    assert_eq!(setup.grant_files(), before);
    assert_eq!(before.len(), 2, "{:?}", shown(&before));
    let (listed, list) = setup.json(&["grant", "--list"]);
    assert_eq!(listed, 0, "{list}");
    assert_eq!(
        list["data"]["repositories"],
        serde_json::json!([]),
        "{list}"
    );
}

#[test]
fn up_refuses_only_the_repository_that_no_person_approved_yet() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.swapped("first", "auth", "web");
    setup.declare("first", "web", &[]);
    grants::grant_all(&setup.state());
    setup.declare("first", "web", &["api"]);

    let (exit, document) = setup.json(&["up", "-w", "first"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::permissions::not_granted",
        "{document}"
    );
    let fields = &document["fields"];
    assert_eq!(fields["repository"], "app", "{document}");
    assert_eq!(
        fields["paths"],
        serde_json::json!([setup.repo("y")]),
        "{document}"
    );
    assert_eq!(
        fields["asks"],
        serde_json::json!([
            "api, nothing granted before, asks to run outside the sandbox, with everything your account can reach"
        ]),
        "{document}"
    );
}

#[test]
fn a_grant_entry_names_its_checkout() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.swapped("first", "auth", "auth-api");
    setup.declare("first", "auth", &["api-web", "keep"]);
    setup.declare("first", "auth-api", &["other"]);
    grants::grant_all(&setup.state());
    setup.declare("first", "auth", &["keep"]);
    setup.declare("first", "auth-api", &["other", "web"]);

    let (exit, document) = setup.json(&["up", "-w", "first"]);
    // A failing run started the units, which the test stops.
    let (down, stopped) = setup.json(&["down", "-w", "first"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::permissions::not_granted",
        "{document}"
    );
    assert_eq!(down, 0, "{stopped}");
}

#[test]
fn a_secret_grant_entry_names_its_checkout() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.fake_op();
    setup.swapped("first", "auth", "auth-api");
    setup.declare_secret("first", "auth", &["keep"], "api-web");
    setup.declare("first", "auth-api", &["other"]);
    grants::grant_all(&setup.state());
    setup.grant_secrets("first");
    setup.declare("first", "auth", &["keep"]);
    setup.declare_secret("first", "auth-api", &["other"], "web");
    grants::grant_all(&setup.state());

    let (exit, document) = setup.json(&["up", "-w", "first"]);
    // A failing run started the units, which the test stops.
    let (down, stopped) = setup.json(&["down", "-w", "first"]);

    assert_eq!(exit, 1, "{document}");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    assert_eq!(
        failures[0]["code"], "mxv::secret::not_granted",
        "{document}"
    );
    assert_eq!(failures[0]["fields"]["unit"], "auth-api-web", "{document}");
    assert_eq!(failures[0]["fields"]["reference"], REFERENCE, "{document}");
    assert!(!document.to_string().contains(FAKE_VALUE), "{document}");
    assert_eq!(down, 0, "{stopped}");
}

#[test]
fn revoke_removes_the_grant_written_before_folders_were_recorded() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.swapped("first", "auth", "web");
    // A grant that an mxv before checkout folders wrote: its scope names
    // the repositories' sources alone.
    let before = multiverse::phase::GrantScope::new(
        "app-app",
        [
            PathBuf::from(setup.repo("x")),
            PathBuf::from(setup.repo("y")),
        ],
    );
    let growth =
        multiverse::phase::Grants::default().growth(&std::collections::BTreeMap::from([(
            "auth-api".parse().unwrap(),
            multiverse::phase::GrantRequest::from(multiverse::phase::Grant::Unsandboxed),
        )]));
    multiverse::phase::Phase::new(setup.state().join("phase"))
        .grant(&before, &growth)
        .unwrap();
    assert_eq!(setup.grant_files().len(), 1);

    let (exit, document) = setup.json(&["revoke", "first", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    // The one old file held the grants of both.
    for revoked in document["data"]["repositories"].as_array().unwrap() {
        assert_eq!(revoked["permissions"], true, "{document}");
    }
    assert!(
        setup.grant_files().is_empty(),
        "{:?}",
        shown(&setup.grant_files())
    );
}

#[test]
fn revoke_of_one_workspace_removes_the_grants_of_its_repositories_for_the_other() {
    let setup = Setup::empty();
    setup.two_repositories();
    setup.swapped("first", "auth", "web");
    setup.swapped("second", "web", "auth");
    grants::grant_all(&setup.state());
    assert_eq!(
        setup.grant_files().len(),
        2,
        "{:?}",
        shown(&setup.grant_files())
    );

    let (exit, document) = setup.json(&["revoke", "first", "--yes"]);
    let (up, refused) = setup.json(&["up", "-w", "second"]);

    assert_eq!(exit, 0, "{document}");
    let rows = document["data"]["repositories"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{document}");
    assert!(
        rows.iter().all(|row| row["permissions"] == true),
        "{document}"
    );
    assert_eq!(up, 1, "{refused}");
    assert!(
        setup.grant_files().is_empty(),
        "{document} {:?}",
        shown(&setup.grant_files())
    );
}
