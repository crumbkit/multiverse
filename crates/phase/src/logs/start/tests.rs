#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the logs that the code under test reads"
)]

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::super::log_path;
use super::{MOST_TAIL_BYTES, log_of_failed_start};
use crate::record::testing::{app, process, workspace, write_file};
use crate::report::{AppOutcome, AppReport, StartProblem};

/// A state directory, and a report which says that the start of `api/server`
/// failed and that its log held a number of bytes when it started.
struct State(tempfile::TempDir, AppReport);

impl State {
    fn started_at(log_start: Option<u64>) -> Self {
        let outcome = AppOutcome::failed(process("server"), StartProblem::exited(Some(1), None));
        let mut report = AppReport::new(app("api"), outcome);
        report.log_start = log_start;
        let state = Self(tempfile::tempdir().unwrap(), report);
        std::fs::create_dir_all(state.log().parent().unwrap()).unwrap();
        state
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn log(&self) -> PathBuf {
        log_path(self.path(), &workspace(), &app("api"), &process("server"))
    }

    fn read(&self) -> Option<String> {
        log_of_failed_start(self.path(), &workspace(), &self.1)
    }
}

/// Returns the read limit as a length.
fn limit() -> usize {
    usize::try_from(MOST_TAIL_BYTES).unwrap()
}

#[test]
fn only_what_the_process_wrote_in_the_failed_start_is_returned() {
    let earlier = "an earlier run\nits unfinished line";
    let state = State::started_at(Some(earlier.len() as u64));
    write_file(&state.log(), &format!("{earlier}one\ntwo"));

    assert_eq!(state.read().as_deref(), Some("one\ntwo"));
}

#[test]
fn a_start_that_wrote_nothing_gives_no_line_of_an_earlier_run() {
    let state = State::started_at(Some(8));
    write_file(&state.log(), "earlier\n");

    assert_eq!(state.read().as_deref(), Some(""));
}

#[test]
fn a_log_that_became_shorter_than_it_was_at_the_start_gives_nothing() {
    let state = State::started_at(Some(100));
    write_file(&state.log(), "another run\n");

    assert_eq!(state.read().as_deref(), Some(""));
}

#[test]
fn a_report_that_does_not_say_where_the_process_started_gives_none() {
    let state = State::started_at(None);
    write_file(&state.log(), "some run\n");

    assert_eq!(state.read(), None);
}

#[test]
fn the_read_is_limited_and_leaves_out_the_line_that_the_limit_cuts() {
    let state = State::started_at(Some(0));
    let huge = "x".repeat(3 * limit());

    write_file(&state.log(), &format!("{huge}\nlast\n"));
    assert_eq!(state.read().as_deref(), Some("last\n"));

    write_file(&state.log(), &format!("first\n{huge}"));
    assert_eq!(state.read().as_deref(), Some(""));

    // A limit that falls just after a line feed cuts no line.
    let whole = format!("{}\n", "y".repeat(limit() - 1));
    write_file(&state.log(), &format!("first\n{whole}"));
    assert_eq!(state.read(), Some(whole));
}

#[test]
fn bytes_that_are_no_text_are_replaced() {
    let state = State::started_at(Some(0));
    std::fs::write(state.log(), b"a\xffb\n").unwrap();

    assert_eq!(state.read().as_deref(), Some("a\u{fffd}b\n"));
}

#[test]
fn a_link_in_place_of_the_log_or_of_its_folder_is_not_followed() {
    let state = State::started_at(Some(0));
    let other = state.path().join("logs/other/api.server.log");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    write_file(&other, "another workspace\n");

    symlink(&other, state.log()).unwrap();
    assert_eq!(state.read(), None);

    std::fs::remove_file(state.log()).unwrap();
    std::fs::hard_link(&other, state.log()).unwrap();
    assert_eq!(state.read(), None);

    std::fs::remove_file(state.log()).unwrap();
    let folder = state.log().parent().unwrap().to_path_buf();
    std::fs::remove_dir(&folder).unwrap();
    symlink(other.parent().unwrap(), &folder).unwrap();
    assert_eq!(state.read(), None);
}

#[test]
fn a_pipe_in_place_of_the_log_is_not_waited_for() {
    let state = State::started_at(Some(0));
    let made = std::process::Command::new("mkfifo")
        .arg(state.log())
        .status()
        .unwrap();
    assert!(made.success());

    assert_eq!(state.read(), None);
}
