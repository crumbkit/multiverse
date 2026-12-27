//! Which servers mxv asks. Each test puts scripts in the place of the servers
//! and their clients, and each client's script notes that it ran.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write fake programs and read what they saved"
)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::manifest::Manifest;
use crate::phase_plan::{self, CallerEnvironment};
use crate::provision::postgres::existing_databases;
use crate::provision::{MysqlSpec, kept_accounts};
use crate::record::{Checkout, Workspace};
use crate::runs::Runs;
use crate::service::native::mysql::server;
use crate::store::{Created, Store};
use crate::testing::unmade_clone;

/// A workspace with a secret and a port for PostgreSQL, in which nothing ever
/// ran, and fake servers and clients on the caller's `PATH`.
struct Setup {
    /// The temporary directory.
    dir: tempfile::TempDir,
    /// The runs, whose caller finds the fake programs.
    runs: Runs,
    /// The workspace.
    workspace: Workspace,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("triage");
        fs::create_dir_all(path.join("app")).unwrap();
        let checkout = Checkout::new(
            "app".to_owned(),
            Path::new("/nowhere/app"),
            path.join("app"),
            "triage".to_owned(),
            "origin/main".to_owned(),
            unmade_clone(),
        );
        let mut workspace = Workspace::new("triage".parse().unwrap(), path, vec![checkout]);
        let store = Store::new(dir.path().join("workspaces"));
        assert_eq!(store.create(&mut workspace).unwrap(), Created::Written);

        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let note = format!("echo \"$*\" >> '{}'", dir.path().join("asked").display());
        for (program, body) in [
            ("postgres", "echo 'postgres (PostgreSQL) 18.6'"),
            ("initdb", ""),
            ("psql", note.as_str()),
            ("mysqld", "echo 'mysqld  Ver 9.7.4 for Linux on x86_64'"),
            ("mysql", note.as_str()),
        ] {
            let path = bin.join(program);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let runs = Runs::new(dir.path())
            .with_services(dir.path().join("services"))
            .with_caller(CallerEnvironment::from_vars([(
                OsString::from("PATH"),
                bin.into_os_string(),
            )]));
        let lock = runs.lock(&workspace.name).unwrap();
        let id = runs.stable_id(&lock, &store, &workspace.name).unwrap();
        drop(lock);
        runs.service_data(&id).unwrap().ensure_secret().unwrap();
        workspace.id = Some(id);
        workspace.ports.insert("mxv-postgres".to_owned(), 41_002);
        Self {
            dir,
            runs,
            workspace,
        }
    }

    /// Returns the file that each fake client writes its arguments to.
    fn asked(&self) -> PathBuf {
        self.dir.path().join("asked")
    }
}

fn manifest(text: &str) -> Manifest {
    Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap()
}

#[test]
fn no_question_goes_to_a_postgres_that_phase_did_not_see_ready() {
    let setup = Setup::new();
    let mut manifest = manifest(
        "[service.db]\nkind = \"postgres\"\ncreatedb = true\ncollation = \"en_US.UTF-8\"\n",
    );
    let former = &mut manifest.former_databases.renamed;
    former.insert("db".to_owned(), "old".to_owned());
    let (runs, workspace) = (&setup.runs, &setup.workspace);

    runs.provision_recreated(workspace, &manifest, &manifest.backends())
        .unwrap();
    assert!(!setup.asked().exists(), "the question of the repair");
    assert!(runs.unused_databases(workspace, &manifest).is_empty());
    assert!(!setup.asked().exists(), "the question of old databases");
    let others = runs.databases_in_another_order(workspace, &manifest);
    assert!(others.is_empty());
    assert!(!setup.asked().exists(), "the question of the order");

    // Everything else that a question needs is there, and the fake `psql` is
    // the one that it would run.
    let cluster = runs.recorded_cluster(workspace, &manifest).unwrap();
    let names = BTreeSet::from(["old".to_owned()]);
    existing_databases(&cluster.psql, cluster.port, &cluster.secret, &names);
    let asked = fs::read_to_string(setup.asked()).unwrap();
    assert!(asked.contains("FROM pg_database"), "{asked}");
}

#[test]
fn no_question_goes_to_a_mysql_that_phase_did_not_see_ready() {
    let setup = Setup::new();
    let manifest = manifest("[service.shop]\nkind = \"mysql\"\n");
    let (runs, workspace) = (&setup.runs, &setup.workspace);
    let id = workspace.id.as_ref().unwrap();
    let data = runs.service_data(id).unwrap();
    fs::create_dir_all(data.mysql_run()).unwrap();
    fs::write(server::socket(&data), "").unwrap();
    let left = data.mysql_run().join("up-abc123");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("client.cnf"), "").unwrap();

    assert!(runs.kept_mysql_accounts(workspace, &manifest).is_empty());
    assert!(!setup.asked().exists());
    // What a killed `up` left goes also when no server runs.
    assert!(!left.exists());

    // Everything else that the question needs is there, and the fake `mysql`
    // is the one that it would run.
    let client = phase_plan::mysql_client(&runs.inputs(workspace, id, &manifest));
    let spec = MysqlSpec::of(&manifest, &client, Some(&data)).unwrap();
    kept_accounts(&spec, &data.secret().unwrap().unwrap());
    let asked = fs::read_to_string(setup.asked()).unwrap();
    assert!(asked.contains("--protocol=SOCKET"), "{asked}");
}
