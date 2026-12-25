use phase::{
    AppName, AppOutcome, AppReport, Note, ProcessName, ProcessState as Phase, Report, RunnerKind,
    StatusRow,
};

use super::rollback::{started_from_nothing, unstopped};
use super::status::ready_of;
use super::up::notes_of;
use crate::name::WorkspaceName;
use crate::runs::ProcessNote;

fn row(state: Phase) -> StatusRow {
    StatusRow::new(
        AppName::try_from("api".to_owned()).unwrap(),
        ProcessName::try_from("main".to_owned()).unwrap(),
        RunnerKind::Host,
        None,
        state,
    )
}

#[test]
fn a_process_is_ready_once_phase_has_seen_it_ready_since_its_last_start() {
    assert_eq!(ready_of(&row(Phase::Ready)), Some(true));
    assert_eq!(ready_of(&row(Phase::Running)), Some(false));
    assert_eq!(ready_of(&row(Phase::Paused)), Some(false));
    assert_eq!(ready_of(&row(Phase::Starting)), Some(false));
    assert_eq!(ready_of(&row(Phase::Restarting)), Some(false));
}

#[test]
fn a_process_that_does_not_run_has_no_readiness() {
    assert_eq!(ready_of(&row(Phase::Stopped)), None);
    assert_eq!(ready_of(&row(Phase::Stopping)), None);
    assert_eq!(ready_of(&row(Phase::Completed)), None);
}

#[test]
fn the_notes_of_a_report_are_the_secret_notes_of_each_app() {
    let db = AppName::try_from("db".to_owned()).unwrap();
    let api = AppName::try_from("api".to_owned()).unwrap();
    let main = || ProcessName::try_from("main".to_owned()).unwrap();
    let report = Report::new(vec![
        AppReport::new(db.clone(), AppOutcome::AlreadyRunning).with_notes(vec![
            Note::secrets_rewritten(&db, main(), 2, 0),
            Note::not_ours(main()),
        ]),
        AppReport::new(api.clone(), AppOutcome::AlreadyRunning).with_notes(vec![
            Note::secrets_kept(&api, main(), "the source could not supply TOKEN"),
            Note::volume_owner_unchecked(&api, "the helper image cannot be pulled"),
        ]),
        AppReport::new(
            AppName::try_from("web".to_owned()).unwrap(),
            AppOutcome::Started,
        ),
    ]);
    let notes = notes_of(&report);
    assert_eq!(
        notes.get("db"),
        Some(&vec![ProcessNote::SecretsRewritten {
            message: "rewrote 2 secret files of db/main".to_owned(),
        }])
    );
    assert_eq!(
        notes.get("api"),
        Some(&vec![
            ProcessNote::SecretsKept {
                message: "api/main still runs with its earlier secret files: the source could not supply TOKEN".to_owned(),
            },
            ProcessNote::VolumeOwnerUnchecked {
                message: "api is running and phase did not check the owner of its volumes: the helper image cannot be pulled".to_owned(),
            },
        ])
    );
    assert_eq!(notes.get("web"), None);
}

#[test]
fn a_restart_because_the_plan_changed_is_noted_with_phases_own_sentence() {
    let api = AppName::try_from("api".to_owned()).unwrap();
    let main = ProcessName::try_from("main".to_owned()).unwrap();
    let report = Report::new(vec![
        AppReport::new(api.clone(), AppOutcome::Started)
            .with_notes(vec![Note::plan_changed(&api, main)]),
    ]);

    let notes = notes_of(&report);

    let note = &notes["api"][0];
    assert!(!note.is_warning());
    assert_eq!(
        note,
        &ProcessNote::PlanChanged {
            message: "restarted api/main because its part of the plan changed".to_owned(),
        }
    );
}

#[test]
fn a_failed_up_rolls_back_only_the_apps_it_started_from_nothing() {
    let name = |text: &str| AppName::try_from(text.to_owned()).unwrap();
    let report = Report::new(vec![
        AppReport::new(name("fresh"), AppOutcome::Started),
        AppReport::new(name("changed"), AppOutcome::Restarted),
        AppReport::new(name("same"), AppOutcome::AlreadyRunning),
    ]);

    let targets = started_from_nothing(&report);

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].app.as_str(), "fresh");
}

#[test]
fn a_rollback_that_cannot_stop_a_unit_names_it_in_a_warning() {
    let name = |text: &str| AppName::try_from(text.to_owned()).unwrap();
    let workspace: WorkspaceName = "triage".parse().unwrap();
    let started = Report::new(vec![
        AppReport::new(name("api"), AppOutcome::Started),
        AppReport::new(name("web"), AppOutcome::Started),
    ]);
    let down = Report::new(vec![
        AppReport::new(name("api"), AppOutcome::StopUncertain),
        AppReport::new(name("web"), AppOutcome::Stopped),
    ]);

    let notes = unstopped(
        &workspace,
        &started_from_nothing(&started),
        Ok(down),
        |_| Vec::new(),
    );

    assert_eq!(
        notes,
        vec![ProcessNote::NotStopped {
            unit: "api".to_owned(),
            message: "mxv started api and could not stop it after the failure: \
                      the deadline passed while phase was stopping it; \
                      `mxv down -w triage api` stops it"
                .to_owned(),
        }]
    );
    assert!(notes[0].is_warning());
}

#[test]
fn a_rollback_whose_down_fails_names_each_unit_it_started_with_phases_reason() {
    let name = |text: &str| AppName::try_from(text.to_owned()).unwrap();
    let workspace: WorkspaceName = "triage".parse().unwrap();
    let started = Report::new(vec![
        AppReport::new(name("api"), AppOutcome::Started),
        AppReport::new(name("db"), AppOutcome::AlreadyRunning),
    ]);
    let notes = unstopped(
        &workspace,
        &started_from_nothing(&started),
        Err("phase could not read the process table: ps failed".to_owned()),
        |_| vec!["web".to_owned(), "worker".to_owned()],
    );

    let messages: Vec<&str> = notes.iter().map(ProcessNote::message).collect();
    assert_eq!(
        messages,
        vec![
            "mxv started api and could not stop it after the failure: \
             phase could not read the process table: ps failed; \
             `mxv down -w triage web worker api` stops it and the running units that depend on it: web, worker"
        ]
    );
}
