use super::unless_interrupted;
use crate::failures::MxvFailure;

/// A failure that a start could return.
fn failure() -> crumbkit::Error {
    MxvFailure::NotFound {
        name: "triage".to_owned(),
    }
    .into()
}

#[test]
fn a_signal_after_every_service_started_still_keeps_the_task_from_running() {
    let ended = unless_interrupted(Some(2), Ok(())).unwrap();
    assert_eq!(ended.unwrap_err().signal, 2);
}

#[test]
fn a_signal_takes_the_place_of_the_failure_of_the_start_that_it_stopped() {
    let ended = unless_interrupted::<()>(Some(15), Err(failure())).unwrap();
    assert_eq!(ended.unwrap_err().signal, 15);
}

#[test]
fn without_a_signal_the_start_keeps_its_result() {
    assert!(unless_interrupted(None, Ok(())).unwrap().is_ok());
    assert!(unless_interrupted::<()>(None, Err(failure())).is_err());
}
