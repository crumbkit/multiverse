#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use super::listing::{listing, listing_within};
use super::{MiseListing, MiseTaskName};

fn passed() -> ExitStatus {
    ExitStatus::from_raw(0)
}

fn name(text: &str) -> MiseTaskName {
    MiseTaskName::new(text).unwrap()
}

#[test]
fn a_listing_is_read_for_its_names_alone() {
    let answer = br#"[{"name":"lint:fix","run":[1],"aliases":{"odd":true}},{"name":"test"}]"#;
    assert_eq!(
        listing(passed(), answer, b""),
        MiseListing::Listed(vec![name("lint:fix"), name("test")])
    );
}

#[test]
fn a_listed_name_that_mise_would_read_as_a_flag_is_left_out() {
    let answer = br#"[{"name":"--version"},{"name":"test"}]"#;
    assert_eq!(
        listing(passed(), answer, b""),
        MiseListing::Listed(vec![name("test")])
    );
}

#[test]
fn a_failing_listing_keeps_what_mise_wrote() {
    assert_eq!(
        listing(ExitStatus::from_raw(256), b"", b"not trusted\n"),
        MiseListing::Refused {
            message: "\"not trusted\"".to_owned()
        }
    );
}

#[test]
fn a_listing_that_is_not_the_expected_json_counts_as_refused() {
    assert!(matches!(
        listing(passed(), b"{}", b""),
        MiseListing::Refused { .. }
    ));
}

/// Returns a command that runs the shell script `script`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test stands a shell script in for mise"
)]
fn script(script: &str) -> std::process::Command {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn a_listing_within_the_wait_is_read() {
    assert_eq!(
        listing_within(
            script("echo '[{\"name\":\"test\"}]'"),
            Duration::from_secs(30)
        ),
        MiseListing::Listed(vec![name("test")])
    );
}

#[test]
fn a_listing_whose_background_process_keeps_the_pipes_open_is_read() {
    let begun = Instant::now();
    let answer = listing_within(script("sleep 20 & echo '[]'"), Duration::from_secs(30));
    assert_eq!(answer, MiseListing::Listed(Vec::new()));
    assert!(begun.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_listing_past_the_wait_is_refused_with_the_wait_it_missed() {
    let begun = Instant::now();
    let answer = listing_within(script("exec sleep 20"), Duration::from_secs(1));
    assert_eq!(
        answer,
        MiseListing::Refused {
            message: "mise did not list the tasks within 1 seconds".to_owned()
        }
    );
    assert!(begun.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_listing_of_a_program_that_does_not_exist_is_missing() {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test names a program that does not exist in place of mise"
    )]
    let command = std::process::Command::new("mxv-no-such-mise");
    assert_eq!(
        listing_within(command, Duration::from_secs(30)),
        MiseListing::Missing
    );
}

#[test]
fn a_mise_name_may_hold_a_colon_and_never_starts_with_a_dash() {
    assert!(MiseTaskName::new("lint:fix").is_some());
    assert!(MiseTaskName::new("-j").is_none());
    assert!(MiseTaskName::new("").is_none());
    assert!(MiseTaskName::new("a b").is_none());
}
