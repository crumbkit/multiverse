use std::time::Duration;

use multiverse::Waited;

use super::sentence;

/// Returns the line about `unit`, whose limit is `seconds`.
fn said(unit: &str, waited: &Waited, seconds: u64) -> String {
    sentence(unit, waited, Duration::from_secs(seconds))
}

#[test]
fn the_line_names_the_unit_its_own_limit_and_what_mxv_waits_for() {
    let port = Waited::Port {
        port: "http".to_owned(),
        number: 22157,
    };
    assert_eq!(
        said("api", &port, 60),
        "mxv waits up to 60 seconds for api to accept connections on port 22157."
    );
    let log = Waited::Log {
        pattern: "^ready$".to_owned(),
    };
    assert_eq!(
        said("worker", &log, 300),
        "mxv waits up to 300 seconds for worker to write the log line that says it is ready."
    );
    assert_eq!(
        said("migrate", &Waited::Exit, 60),
        "mxv waits up to 60 seconds for migrate to finish."
    );
    assert_eq!(
        said("mxv-postgres", &Waited::Service, 180),
        "mxv waits up to 180 seconds for mxv-postgres to be ready."
    );
}

#[test]
fn the_line_shows_a_control_character_of_a_unit_name_as_its_escape() {
    assert_eq!(
        said("a\u{1b}[2Kb\n", &Waited::Exit, 60),
        "mxv waits up to 60 seconds for a\\u{1b}[2Kb\\u{a} to finish."
    );
}
