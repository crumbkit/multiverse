#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a fake mysqld and read the files that prepare writes"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::{
    DataState, MOST_SOCKET_BYTES, Server, ServerError, command, data_state, init_sql, prepare,
    refusal,
};
use crate::disk::service_data::ServiceData;
use crate::redacted::Redacted;

fn server(dir: &Path, program: PathBuf) -> Server {
    Server {
        program,
        data: ServiceData::at(dir.join("s")),
        port: 10_001,
    }
}

/// Writes a fake `mysqld` into `dir` that records its arguments in
/// `calls`, makes the directory that `--datadir` names and writes a file
/// into it, and exits with `code`.
fn fake_mysqld(dir: &Path, code: i32) -> PathBuf {
    let program = dir.join("mysqld");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"$*\" >> {calls}\nfor word in \"$@\"; do case \"$word\" in --datadir=*) data=\"${{word#--datadir=}}\";; esac; done\nmkdir -p \"$data\" && echo made > \"$data/ibdata1\"\nexit {code}\n",
            calls = dir.join("calls").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

#[test]
fn a_missing_or_empty_data_directory_holds_no_data() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        data_state(&dir.path().join("none")),
        DataState::Absent
    ));
    assert!(matches!(data_state(dir.path()), DataState::Absent));
    std::fs::write(dir.path().join("ibdata1"), "x").unwrap();
    assert!(matches!(data_state(dir.path()), DataState::Present));
}

#[test]
fn a_data_directory_that_cannot_be_listed_refuses_and_initialises_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), fake_mysqld(dir.path(), 0));
    let data = server.data.mysql();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o000)).unwrap();
    let refused = refusal(&server.data);
    let prepared = prepare(&server, &Redacted::new("secret".to_owned()));
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    let refused = refused.unwrap();
    assert_eq!(refused.code(), "mxv::mysql::data_unreadable");
    assert!(
        refused.to_string().contains("initialises nothing over it"),
        "{refused}"
    );
    assert!(matches!(prepared, Err(ServerError::Unreadable { .. })));
    assert!(!dir.path().join("calls").exists());
}

#[test]
fn a_socket_path_over_103_bytes_refuses() {
    let long = PathBuf::from("/").join("d".repeat(MOST_SOCKET_BYTES));
    let server = server(&long, PathBuf::from("/bin/mysqld"));
    let refused = refusal(&server.data).unwrap();
    assert_eq!(refused.code(), "mxv::mysql::socket_path");
    assert!(
        refused
            .to_string()
            .contains("more than the 103 that macOS allows"),
        "{refused}"
    );
    assert!(matches!(
        prepare(&server, &Redacted::new("secret".to_owned())),
        Err(ServerError::SocketPath { .. })
    ));
}

#[test]
fn a_missing_data_directory_is_made_in_mysql_init_and_renamed_once_mysqld_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), fake_mysqld(dir.path(), 0));
    prepare(&server, &Redacted::new("secret".to_owned())).unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(
        calls.trim(),
        format!(
            "--no-defaults --initialize-insecure --datadir={}",
            server.data.mysql_init().display()
        )
    );
    assert!(server.data.mysql().join("ibdata1").is_file());
    assert!(!server.data.mysql_init().exists());
    let run = server.data.mysql_run();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&run), 0o700);
    assert_eq!(mode(&run.join("init.sql")), 0o600);
    assert_eq!(
        std::fs::read_to_string(run.join("init.sql")).unwrap(),
        init_sql(&Redacted::new("secret".to_owned()))
    );
}

#[test]
fn a_left_mysql_init_directory_is_deleted_before_the_next_initialisation() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), fake_mysqld(dir.path(), 0));
    std::fs::create_dir_all(server.data.mysql_init()).unwrap();
    std::fs::write(server.data.mysql_init().join("partial"), "x").unwrap();
    prepare(&server, &Redacted::new("secret".to_owned())).unwrap();
    assert!(!server.data.mysql().join("partial").exists());
    assert!(server.data.mysql().join("ibdata1").is_file());
}

#[test]
fn a_failed_initialisation_keeps_no_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), fake_mysqld(dir.path(), 1));
    let error = prepare(&server, &Redacted::new("secret".to_owned())).unwrap_err();
    assert_eq!(error.code(), "mxv::mysql::init");
    assert!(!server.data.mysql().exists());
}

#[test]
fn present_data_is_not_initialised_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = server(dir.path(), fake_mysqld(dir.path(), 0));
    std::fs::create_dir_all(server.data.mysql()).unwrap();
    std::fs::write(server.data.mysql().join("kept"), "x").unwrap();
    prepare(&server, &Redacted::new("secret".to_owned())).unwrap();
    assert!(!dir.path().join("calls").exists());
    assert!(server.data.mysql().join("kept").is_file());
}

#[test]
fn the_init_file_makes_the_admin_the_one_account_and_drops_root() {
    assert_eq!(
        init_sql(&Redacted::new("it's".to_owned())),
        "CREATE USER IF NOT EXISTS 'mxv-admin'@'localhost' IDENTIFIED BY 'it''s';\n\
         ALTER USER 'mxv-admin'@'localhost' IDENTIFIED BY 'it''s' ACCOUNT UNLOCK;\n\
         GRANT ALL ON *.* TO 'mxv-admin'@'localhost' WITH GRANT OPTION;\n\
         DROP USER IF EXISTS 'root'@'localhost';\n"
    );
}

#[test]
fn mysqld_reads_no_option_file_and_listens_on_127_0_0_1_alone() {
    let server = server(Path::new("/d"), PathBuf::from("/bin/mysqld"));
    assert_eq!(
        command(&server),
        [
            "/bin/mysqld",
            "--no-defaults",
            "--datadir=/d/s/mysql",
            "--socket=/d/s/mysql.run/mysqld.sock",
            "--pid-file=/d/s/mysql.run/mysqld.pid",
            "--port=10001",
            "--bind-address=127.0.0.1",
            "--mysqlx=OFF",
            "--disable-log-bin",
            "--skip-name-resolve",
            "--init-file=/d/s/mysql.run/init.sql",
        ]
    );
}
