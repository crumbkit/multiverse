use std::ffi::OsString;
use std::path::Path;

use super::{parse, password};

fn words(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

#[test]
fn the_command_line_names_the_program_the_service_data_the_port_and_the_major_version() {
    let cluster = parse(&words(&[
        "/opt/pg/bin/postgres",
        "/data/services/id",
        "41002",
        "18",
    ]))
    .unwrap();
    assert_eq!(cluster.program, Path::new("/opt/pg/bin/postgres"));
    assert_eq!(cluster.data.dir(), Path::new("/data/services/id"));
    assert_eq!((cluster.port, cluster.major), (41_002, 18));
}

#[test]
fn a_command_line_with_a_missing_argument_or_a_bad_port_is_refused_as_usage() {
    for line in [
        words(&["/opt/pg/bin/postgres", "/data", "41002"]),
        words(&["/opt/pg/bin/postgres", "/data", "0", "18"]),
        words(&["/opt/pg/bin/postgres", "/data", "port", "18"]),
        words(&["/opt/pg/bin/postgres", "/data", "41002", "eighteen"]),
    ] {
        let failure = parse(&line).unwrap_err();
        assert_eq!(failure.code, "mxv::postgres::usage", "{line:?}");
    }
}

#[test]
fn the_password_comes_from_the_variable_that_phase_gives() {
    let value = ["pass", "word"].concat();
    let vars = vec![(
        OsString::from(multiverse::POSTGRES_PASSWORD_VARIABLE),
        OsString::from(&value),
    )];
    assert!(password(&vars).is_ok());
}

#[test]
fn without_the_variable_the_start_is_refused_as_usage() {
    assert_eq!(password(&[]).unwrap_err().code, "mxv::postgres::usage");
}
