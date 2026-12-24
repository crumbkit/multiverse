//! End-to-end tests of `mxv up` with a manifest in which two MySQL account
//! names get one account. mxv refuses it before it looks for a MySQL, so
//! the tests need none.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that they and the code under test write"
)]

#[path = "support/git.rs"]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

/// The workspace that each test makes.
const WORKSPACE: &str = "mxvtest-accounts";

/// A temporary directory with the repositories `one/app` and `two/app`, a
/// workspace root, a home and the XDG directories.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for parent in ["one", "two"] {
            let parent = setup.root().join(parent);
            fs::create_dir(&parent).unwrap();
            repository(&parent);
        }
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let root = self.root();
        let output = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .arg("--json")
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
            .output()
            .unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Makes the workspace with `args` after its name.
    fn workspace(&self, args: &[&str]) {
        let mut all = vec!["new", WORKSPACE];
        all.extend(args);
        let (exit, document) = self.json(&all);
        assert_eq!(exit, 0, "{document}");
    }

    /// Makes the workspace of one checkout with `manifest` as the workspace
    /// manifest.
    fn with_workspace_manifest(&self, manifest: &str) {
        let file = self.root().join("shop.toml");
        fs::write(&file, manifest).unwrap();
        let file = file.display().to_string();
        self.workspace(&["--repo", "one/app", "--manifest", &file]);
    }

    /// Writes `manifest` as the `mxv.toml` of the checkout `folder`.
    fn write(&self, folder: &str, manifest: &str) {
        let checkout = self.root().join("workspaces").join(WORKSPACE).join(folder);
        fs::write(checkout.join("mxv.toml"), manifest).unwrap();
    }

    /// Asserts that `mxv up` refuses the workspace with the two account
    /// names `names` and their account `account`, and that it changes no
    /// file but the two records that every `mxv up` writes before it reads a
    /// manifest: the usage log, and the mark of the workspace's last use.
    fn assert_up_refuses(&self, names: [&str; 2], account: &str) {
        let before = files(&self.root());
        let (exit, document) = self.json(&["up", "-w", WORKSPACE]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], "mxv::manifest::invalid", "{document}");
        let message = document["message"].as_str().unwrap();
        for name in names.into_iter().chain([account]) {
            assert!(message.contains(&format!("\"{name}\"")), "{document}");
        }
        let after = files(&self.root());
        let state = self.root().join("state/mxv");
        let mark = state.join("runs").join(WORKSPACE).join(".touched");
        let records = [state.join("usage.jsonl"), mark.clone()];
        let changed: Vec<&PathBuf> = before
            .keys()
            .chain(after.keys())
            .filter(|path| before.get(*path) != after.get(*path))
            .filter(|path| !records.contains(path) && !mark.starts_with(path))
            .collect();
        assert!(changed.is_empty(), "{changed:?}");
    }
}

/// Returns each file, directory and link below `dir`, with the bytes of
/// each file.
fn files(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let bytes = kind.is_file().then(|| fs::read(entry.path()).unwrap());
            if kind.is_dir() {
                left.push(entry.path());
            }
            found.insert(entry.path(), bytes);
        }
    }
    found
}

/// Returns a manifest with the mysql services `services` and the processes
/// `units`, each with the services it needs.
fn manifest(units: &[(&str, &[&str])], services: &[&str]) -> String {
    let mut text: String = services
        .iter()
        .map(|name| format!("[service.{name}]\nkind = \"mysql\"\n\n"))
        .collect();
    for (unit, needs) in units {
        text.push_str(&format!(
            "[processes.{unit}]\nargv = [\"true\"]\nneeds = {needs:?}\n\n"
        ));
    }
    text
}

#[test]
fn up_refuses_two_units_of_one_mysql_service_with_one_account() {
    let setup = Setup::new();
    setup.with_workspace_manifest(&manifest(
        &[
            ("checkout-payments-worker-59765", &["db"]),
            ("checkout-payments-worker-60970", &["db"]),
        ],
        &["db"],
    ));
    setup.assert_up_refuses(
        [
            "checkout-payments-worker-59765.db",
            "checkout-payments-worker-60970.db",
        ],
        "checkout-payments-worke-ca16e5d1",
    );
}

#[test]
fn up_refuses_two_units_of_two_mysql_services_with_one_account() {
    let setup = Setup::new();
    setup.with_workspace_manifest(&manifest(
        &[
            ("checkout-payments-worker-49976", &["db0"]),
            ("checkout-payments-worker-86949", &["db1"]),
        ],
        &["db0", "db1"],
    ));
    setup.assert_up_refuses(
        [
            "checkout-payments-worker-49976.db0",
            "checkout-payments-worker-86949.db1",
        ],
        "checkout-payments-worke-41e58df7",
    );
}

#[test]
fn up_names_the_two_mysql_accounts_and_the_fix_in_the_owner_signed_words() {
    let setup = Setup::new();
    setup.with_workspace_manifest(&manifest(
        &[
            ("checkout-payments-worker-49976", &["db0"]),
            ("checkout-payments-worker-86949", &["db1"]),
        ],
        &["db0", "db1"],
    ));
    let (exit, document) = setup.json(&["up", "-w", WORKSPACE]);
    assert_eq!(exit, 1, "{document}");
    let manifest = setup
        .root()
        .join("workspaces")
        .join(WORKSPACE)
        .join("mxv.toml");
    assert_eq!(
        document["message"],
        format!(
            "\"{}\": the MySQL accounts \"checkout-payments-worker-49976.db0\" and \"checkout-payments-worker-86949.db1\" would both be named \"checkout-payments-worke-41e58df7\", because mxv shortens an account name longer than 32 bytes, MySQL's limit",
            manifest.display()
        ),
        "{document}"
    );
    assert_eq!(
        document["recovery"]["repair"],
        "rename one of these units or mysql services in the mxv.toml that declares it; a container that the command stops or starts loses what it holds outside a named volume",
        "{document}"
    );
}

#[test]
fn up_refuses_one_unit_with_one_account_for_two_mysql_services() {
    let services = [
        "checkout-payments-store-82879",
        "checkout-payments-store-103883",
    ];
    let setup = Setup::new();
    setup.with_workspace_manifest(&manifest(&[("web", &services)], &services));
    setup.assert_up_refuses(
        [
            "web.checkout-payments-store-82879",
            "web.checkout-payments-store-103883",
        ],
        "web.checkout-payments-s-99247f72",
    );
}

#[test]
fn up_refuses_the_tasks_of_two_mysql_services_with_one_account() {
    let setup = Setup::new();
    setup.with_workspace_manifest(&manifest(
        &[("web", &[])],
        &[
            "checkout-payments-store-19603",
            "checkout-payments-store-107834",
        ],
    ));
    setup.assert_up_refuses(
        [
            "mxv-task.checkout-payments-store-19603",
            "mxv-task.checkout-payments-store-107834",
        ],
        "mxv-task.checkout-payme-76044b46",
    );
}

#[test]
fn up_refuses_two_units_of_a_checkouts_own_file_with_one_account() {
    let setup = Setup::new();
    setup.workspace(&["--repo", "one/app"]);
    setup.write(
        "app",
        &manifest(
            &[
                ("checkout-payments-worker-30468", &["db"]),
                ("checkout-payments-worker-61848", &["db"]),
            ],
            &["db"],
        ),
    );
    setup.assert_up_refuses(
        [
            "app-checkout-payments-worker-30468.app-db",
            "app-checkout-payments-worker-61848.app-db",
        ],
        "app-checkout-payments-w-91914f29",
    );
}

#[test]
fn up_refuses_two_checkouts_whose_units_get_one_account_in_the_merged_manifest() {
    let folders = [
        "checkout-payments-service-37632",
        "checkout-payments-service-59806",
    ];
    let setup = Setup::new();
    setup.workspace(&[
        "--repo", "one/app", "--as", folders[0], "--repo", "two/app", "--as", folders[1],
    ]);
    for folder in folders {
        setup.write(folder, &manifest(&[("web", &["db"])], &["db"]));
    }
    setup.assert_up_refuses(
        [
            "checkout-payments-service-37632-web.checkout-payments-service-37632-db",
            "checkout-payments-service-59806-web.checkout-payments-service-59806-db",
        ],
        "checkout-payments-servi-7f8c0f19",
    );
}
