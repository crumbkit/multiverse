use std::ffi::OsString;
use std::path::Path;

use super::{parse, password};

fn words(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

#[test]
fn the_command_line_names_the_program_the_service_data_and_the_port() {
    let server = parse(&words(&[
        "/opt/my/bin/mysqld",
        "/data/services/id",
        "41003",
    ]))
    .unwrap();
    assert_eq!(server.program, Path::new("/opt/my/bin/mysqld"));
    assert_eq!(server.data.dir(), Path::new("/data/services/id"));
    assert_eq!(server.port, 41_003);
}

#[test]
fn a_command_line_with_a_missing_argument_or_a_bad_port_is_refused_as_usage() {
    for line in [
        words(&["/opt/my/bin/mysqld", "/data"]),
        words(&["/opt/my/bin/mysqld", "/data", "0"]),
        words(&["/opt/my/bin/mysqld", "/data", "port"]),
        words(&["/opt/my/bin/mysqld", "/data", "41003", "extra"]),
    ] {
        let failure = parse(&line).unwrap_err();
        assert_eq!(failure.code, "mxv::mysql::usage", "{line:?}");
    }
}

#[test]
fn the_password_comes_from_the_variable_that_phase_gives() {
    let value = ["pass", "word"].concat();
    let vars = vec![(
        OsString::from(multiverse::MYSQL_PASSWORD_VARIABLE),
        OsString::from(&value),
    )];
    assert!(password(&vars).is_ok());
}

#[test]
fn without_the_variable_the_start_is_refused_as_usage() {
    assert_eq!(password(&[]).unwrap_err().code, "mxv::mysql::usage");
}
