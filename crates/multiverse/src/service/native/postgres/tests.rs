#![expect(
    clippy::disallowed_methods,
    reason = "the tests write fake PostgreSQL programs and plant the directories that a stopped initdb leaves"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use secrecy::ExposeSecret;
use tempfile::TempDir;

use super::{Cluster, ClusterError, group, identifier, literal, prepare, url};
use crate::disk::service_data::ServiceData;
use crate::redacted::Redacted;

/// Writes an executable shell script `name` in `dir` that runs `body`.
fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A temporary directory with fake `initdb` and `postgres` programs in
/// `bin`, which save their arguments and input in `calls`, and the
/// service data in `data`. The fake `initdb` makes the directory after
/// `-D` with `mkdir`, so it fails when the directory exists, as `initdb`
/// does with a directory that is not empty.
struct Fake {
    dir: TempDir,
}

impl Fake {
    fn new(initdb_exit: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let calls = dir.path().join("calls");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&calls).unwrap();
        let calls = calls.display();
        script(
            &bin,
            "initdb",
            &format!(
                "echo \"$*\" > {calls}/initdb.args\ncat > {calls}/initdb.input\nmkdir \"$2\" || exit 1\necho 18 > \"$2/PG_VERSION\"\nexit {initdb_exit}"
            ),
        );
        script(
            &bin,
            "postgres",
            &format!("echo \"$*\" > {calls}/single.args\ncat > {calls}/single.input"),
        );
        Self { dir }
    }

    fn cluster(&self) -> Cluster {
        Cluster {
            program: self.dir.path().join("bin/postgres"),
            major: 18,
            data: ServiceData::at(self.dir.path().join("data")),
            port: 41_002,
        }
    }

    fn call(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.dir.path().join("calls").join(name)).ok()
    }
}

fn password() -> Redacted {
    Redacted::new(["pass", "word", "-", "one"].concat())
}

#[test]
fn a_missing_cluster_is_made_in_postgres_init_and_renamed_once_initdb_exits_0() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    prepare(&cluster, &password()).unwrap();
    assert!(cluster.data.postgres().join("PG_VERSION").is_file());
    assert!(!cluster.data.postgres_init().exists());
    let args = fake.call("initdb.args").unwrap();
    assert!(
        args.contains("-U mxv-admin --pwfile=/dev/stdin --auth=scram-sha-256"),
        "{args}"
    );
    assert!(!args.contains(password().expose_secret()), "{args}");
    assert_eq!(
        fake.call("initdb.input").unwrap(),
        format!("{}\n", password().expose_secret())
    );
}

#[test]
fn a_left_postgres_init_directory_is_deleted_and_initdb_runs_again() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    fs::create_dir_all(cluster.data.postgres_init().join("base")).unwrap();
    fs::write(cluster.data.postgres_init().join("base/left"), "half").unwrap();
    prepare(&cluster, &password()).unwrap();
    assert!(cluster.data.postgres().join("PG_VERSION").is_file());
    assert!(!cluster.data.postgres().join("base/left").exists());
}

#[test]
fn an_initdb_that_fails_leaves_no_cluster_and_fails_as_init() {
    let fake = Fake::new(1);
    let cluster = fake.cluster();
    let error = prepare(&cluster, &password()).unwrap_err();
    assert!(matches!(error, ClusterError::Init { .. }), "{error}");
    assert_eq!(error.code(), "mxv::postgres::init");
    assert!(!cluster.data.postgres().exists());
    assert!(fake.call("single.args").is_none());
}

#[test]
fn a_cluster_of_another_major_version_refuses_and_starts_nothing() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    fs::create_dir_all(cluster.data.postgres()).unwrap();
    fs::write(cluster.data.postgres().join("PG_VERSION"), "14\n").unwrap();
    let error = prepare(&cluster, &password()).unwrap_err();
    assert_eq!(error.code(), "mxv::postgres::cluster_version");
    let message = error.to_string();
    assert!(
        message.contains("PostgreSQL 14") && message.contains("version 18"),
        "{message}"
    );
    // The steps beside the message hold the repairs, and leave the ones that
    // lose the databases to a person.
    assert!(
        message.contains("changed nothing in the cluster"),
        "{message}"
    );
    for order in ["delete", "mxv remove", "mxv up", "mxv down"] {
        assert!(!message.contains(order), "{message}");
    }
    assert!(fake.call("initdb.args").is_none());
    assert!(fake.call("single.args").is_none());
}

#[test]
fn a_pg_version_that_cannot_be_read_refuses_names_the_file_and_runs_no_initdb() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    // A directory in place of the file fails every read, as a file without
    // read permission does, and also fails for a test that runs as root.
    fs::create_dir_all(cluster.data.postgres().join("PG_VERSION")).unwrap();
    let error = prepare(&cluster, &password()).unwrap_err();
    assert!(matches!(error, ClusterError::Unreadable { .. }), "{error}");
    assert_eq!(error.code(), "mxv::postgres::cluster_unreadable");
    let message = error.to_string();
    let file = cluster.data.postgres().join("PG_VERSION");
    assert!(message.contains(&file.display().to_string()), "{message}");
    assert!(!message.contains("delete"), "{message}");
    assert!(fake.call("initdb.args").is_none());
    assert!(fake.call("single.args").is_none());
    assert!(!cluster.data.postgres_init().exists());
}

#[test]
fn a_cluster_directory_that_holds_files_and_no_pg_version_refuses_and_runs_no_initdb() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    fs::create_dir_all(cluster.data.postgres().join("base")).unwrap();
    let error = prepare(&cluster, &password()).unwrap_err();
    assert_eq!(error.code(), "mxv::postgres::cluster_unreadable");
    assert!(error.to_string().contains("PG_VERSION"), "{error}");
    assert!(fake.call("initdb.args").is_none());
}

#[test]
fn an_empty_cluster_directory_is_no_cluster_and_initdb_makes_one() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    fs::create_dir_all(cluster.data.postgres()).unwrap();
    prepare(&cluster, &password()).unwrap();
    assert!(fake.call("initdb.args").is_some());
    assert!(cluster.data.postgres().join("PG_VERSION").is_file());
}

#[test]
fn a_cluster_of_the_same_major_starts_and_gets_the_superusers_password_on_standard_input() {
    let fake = Fake::new(0);
    let cluster = fake.cluster();
    fs::create_dir_all(cluster.data.postgres()).unwrap();
    fs::write(cluster.data.postgres().join("PG_VERSION"), "18\n").unwrap();
    prepare(&cluster, &password()).unwrap();
    assert!(fake.call("initdb.args").is_none());
    let args = fake.call("single.args").unwrap();
    assert!(args.starts_with("--single -D "), "{args}");
    // A statement that fails writes no STATEMENT line, which would hold
    // the password, to the server's log.
    assert!(args.contains("-c log_min_error_statement=panic"), "{args}");
    assert!(!args.contains(password().expose_secret()), "{args}");
    assert_eq!(
        fake.call("single.input").unwrap(),
        format!(
            "ALTER ROLE \"mxv-admin\" PASSWORD '{}'\n",
            password().expose_secret()
        )
    );
}

#[test]
fn names_and_values_are_quoted_for_sql_and_a_group_role_names_its_service() {
    assert_eq!(identifier("my\"db"), "\"my\"\"db\"");
    assert_eq!(literal("it's"), "'it''s'");
    assert_eq!(group("db"), "mxv-db-db");
    assert_eq!(
        url("web", "pw", "5432", "db"),
        "postgres://web:pw@127.0.0.1:5432/db"
    );
}
