//! Tests of when a failed `docker compose up` settles that Docker creates no
//! container for it.

use std::os::unix::process::ExitStatusExt as _;

use super::{Finished, refused_or_done};

/// Compose's progress line of a container that it asked Docker for.
const CREATING: &str = " Container phase-0a1b-db.server  Creating \n";

/// Returns a `docker compose up` that exited with `code` and printed
/// `stderr`.
fn exited(code: i32, stderr: &str) -> Finished {
    Finished {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: String::new(),
        stderr: stderr.to_owned(),
    }
}

/// Returns a failed `docker compose up` that asked Docker for a container,
/// which the daemon answered with `answer`.
fn answered(answer: &str) -> Finished {
    exited(
        1,
        &format!("{CREATING}Error response from daemon: {answer}\n"),
    )
}

#[test]
fn a_compose_up_that_succeeded_is_settled() {
    assert!(refused_or_done(&exited(0, CREATING)));
}

#[test]
fn an_ordinary_refusal_of_docker_is_settled() {
    for answer in [
        "failed to set up container networking: driver failed programming external connectivity on endpoint phase-0a1b-db.server (c0c0): Bind for 127.0.0.1:80 failed: port is already allocated",
        "No such image: store:1",
        "invalid mount config for type \"bind\": bind source path does not exist: /srv/data",
        "all predefined address pools have been fully subnetted",
    ] {
        assert!(refused_or_done(&answered(answer)), "{answer}");
    }
    // Compose puts its own words before the daemon's answer.
    assert!(refused_or_done(&exited(
        1,
        "failed to create network phase-0a1b-db_default: Error response from daemon: all predefined address pools have been fully subnetted\n",
    )));
}

#[test]
fn a_refusal_of_the_compose_file_is_settled() {
    for stderr in [
        "validating -: services.db additional properties 'x' not allowed",
        "service \"db\" refers to undefined volume data: invalid compose project",
        "no such service: db",
    ] {
        assert!(refused_or_done(&exited(1, stderr)), "{stderr}");
    }
}

#[test]
fn an_answer_after_which_docker_may_go_on_is_not_settled() {
    for answer in [
        "Conflict. The container name \"/phase-0a1b-db.server\" is already in use by container \"c0c0\".",
        "context canceled",
        "request cancelled",
        "interrupt",
        "the request was interrupted",
        "unexpected EOF",
        "read unix docker.sock: connection reset by peer",
        "net/http: TLS handshake timeout",
        "read tcp 10.0.0.2:2376: operation timed out",
        "write unix docker.sock: broken pipe",
        "context deadline exceeded",
        "upstream closed the stream",
    ] {
        assert!(!refused_or_done(&answered(answer)), "{answer}");
    }
}

#[test]
fn an_answer_of_a_gateway_before_docker_is_not_settled() {
    for page in [
        "<html><head><title>502 Bad Gateway</title></head></html>",
        "<html><body><h1>503 Service Unavailable</h1></body></html>",
        "<html><head><title>504 Gateway Time-out</title></head></html>",
        "504 Gateway Timeout",
    ] {
        assert!(!refused_or_done(&answered(page)), "{page}");
    }
    // The docker client also reports such a status in its own words.
    assert!(!refused_or_done(&exited(
        1,
        "request returned 502 Bad Gateway for API route and version http://docker/v1.56/containers/create, check if the server supports the requested API version",
    )));
}

#[test]
fn a_failure_without_an_answer_is_not_settled() {
    for stderr in [
        "",
        CREATING,
        "Cannot connect to the Docker daemon at unix:///docker.sock",
        "a sentence that phase does not know",
    ] {
        assert!(!refused_or_done(&exited(1, stderr)), "{stderr}");
    }
}

// The docker program exits with 255 when a signal ended its compose plugin,
// and with 130 after a Ctrl-C at the terminal, whatever it had printed.
#[test]
fn a_compose_up_that_a_signal_ended_is_not_settled() {
    let refused = "Error response from daemon: No such image: store:1";
    for code in [130, 255] {
        assert!(!refused_or_done(&exited(code, CREATING)), "{code}");
        assert!(!refused_or_done(&exited(code, refused)), "{code}");
    }
    let killed = Finished {
        status: std::process::ExitStatus::from_raw(9),
        ..exited(0, refused)
    };
    assert!(!refused_or_done(&killed));
}

#[test]
fn a_name_that_contains_an_unsettled_word_does_not_keep_a_refusal_open() {
    for unit in ["geofence", "connection-pool", "timeout", "conflict"] {
        let stderr = format!(
            " Container phase-0a1b-{unit}.server  Creating \nError response from daemon: failed to set up container networking: driver failed programming external connectivity on endpoint phase-0a1b-{unit}.server (c0c0): Bind for 127.0.0.1:80 failed: port is already allocated\n"
        );
        assert!(refused_or_done(&exited(1, &stderr)), "{unit}");
        assert!(
            refused_or_done(&answered(&format!("No such image: {unit}:1"))),
            "{unit}"
        );
    }
}
