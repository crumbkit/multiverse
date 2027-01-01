use std::time::Duration;

use serde_json::json;

use super::{AppOutcome, AppReport, Report, StartProblem};

fn report() -> Report {
    Report::new(vec![
        AppReport::new(
            "api".parse().unwrap(),
            AppOutcome::failed(
                "server".parse().unwrap(),
                StartProblem::port_taken("http".parse().unwrap(), vec![4242]),
            ),
        ),
        AppReport::new("auth".parse().unwrap(), AppOutcome::Started),
        AppReport::new(
            "worker".parse().unwrap(),
            AppOutcome::failed("run".parse().unwrap(), StartProblem::exited(Some(2), None)),
        ),
        AppReport::new(
            "web".parse().unwrap(),
            AppOutcome::failed(
                "dev".parse().unwrap(),
                StartProblem::not_ready(Duration::from_secs(60)),
            ),
        ),
    ])
}

#[test]
fn a_report_survives_a_trip_through_json() {
    let json = serde_json::to_string(&report()).unwrap();
    assert_eq!(serde_json::from_str::<Report>(&json).unwrap(), report());
}

#[test]
fn a_report_holds_each_outcome_beside_its_app() {
    let json = serde_json::to_value(report()).unwrap();
    assert_eq!(
        json["apps"][0],
        json!({
            "app": "api",
            "outcome": "failed",
            "process": "server",
            "problem": {"kind": "port-taken", "port": "http", "holders": [4242]},
        })
    );
    assert_eq!(
        json["apps"][1],
        json!({"app": "auth", "outcome": "started"})
    );
}

#[test]
fn a_start_problem_writes_its_wait_in_milliseconds() {
    let json = serde_json::to_value(report()).unwrap();
    assert_eq!(json["apps"][3]["problem"]["waited_ms"], 60_000);
}

#[test]
fn an_exit_names_its_status_or_signal_and_points_to_the_log() {
    assert_eq!(
        StartProblem::exited(Some(3), None).to_string(),
        "it exited with status 3; its log holds its output, which the host program's `logs` command shows, such as `mxv logs <app>`"
    );
    assert!(
        StartProblem::exited(None, Some(9))
            .to_string()
            .starts_with("signal 9 ended it;")
    );
}

#[test]
fn a_plan_change_note_names_the_app_and_process_and_why_up_restarted_it() {
    let app = "api".parse().unwrap();
    let changed = super::Note::plan_changed(&app, "server".parse().unwrap());
    let unrecorded = super::Note::plan_unrecorded(&app, "server".parse().unwrap());

    assert_eq!(
        serde_json::to_value(&changed).unwrap(),
        json!({
            "note": "plan-changed",
            "process": "server",
            "message": "restarted api/server because its part of the plan changed",
        })
    );
    assert_eq!(
        serde_json::to_value(&unrecorded).unwrap()["message"],
        "restarted api/server because the run record does not say which part of the plan it started from"
    );
}

#[test]
fn a_value_change_note_is_a_plan_change_note_that_says_which_of_the_two_reasons_holds() {
    let app = "api".parse().unwrap();
    let changed = super::Note::value_changed(&app, "server".parse().unwrap());
    let unrecorded = super::Note::values_unrecorded(&app, "server".parse().unwrap());

    assert_eq!(
        serde_json::to_value(&changed).unwrap(),
        json!({
            "note": "plan-changed",
            "process": "server",
            "message": "restarted api/server because the value of a variable it uses changed",
        })
    );
    assert_eq!(
        serde_json::to_value(&unrecorded).unwrap()["message"],
        "restarted api/server because the run record does not say which values it started with"
    );
}
