use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::ContainerError as Error;
use crate::engine::container::command::{
    ChildEnv as _, Referenced, compose_docker_line, message, run_program_until, says_missing,
};
use crate::engine::container::compose::{UpFailure, up_failure, without_image_user};
use crate::engine::container::names::{
    ContainerId, Identity, Label, LabelPrefix, Labels, Scope, ServiceName, VolumeKey, VolumeName,
};
use crate::engine::container::objects::{
    ContainerState, STOP_TIMEOUT_FORMAT, mint_container, mint_volume, stop_timeout_of,
};
use crate::name::{AppName, WorkspaceId};
use crate::record::DockerCause;

/// A workspace id of the tests.
const WORKSPACE: &str = "0123456789abcdef0123456789abcdef";

/// A container id of the tests.
const ID: &str = "4f1c0a8e9b7d6c5a4f1c0a8e9b7d6c5a4f1c0a8e9b7d6c5a4f1c0a8e9b7d6c5a";

fn service(name: &str) -> ServiceName {
    ServiceName::new(name).unwrap()
}

fn key(name: &str) -> VolumeKey {
    VolumeKey::new(name).unwrap()
}

/// The run record that [`scope`] writes into its objects' labels.
const RUN_RECORD: &str = "/state/phase/runs/record.json";

/// Returns an object's labels as `docker inspect` prints them with
/// `{{json .Labels}}`: the scope's run record, and the workspace id, app and
/// `label` labels, where an empty value leaves its label out.
fn printed_labels(workspace: &str, app: &str, label: &str, object: &str) -> String {
    printed_labels_of(RUN_RECORD, workspace, app, label, object)
}

/// Like [`printed_labels`], for an object that names the run record
/// `run_record`; an empty one leaves the label out.
fn printed_labels_of(
    run_record: &str,
    workspace: &str,
    app: &str,
    label: &str,
    object: &str,
) -> String {
    let mut labels = serde_json::Map::new();
    for (key, value) in [
        ("mxv.run-record", run_record),
        ("mxv.workspace-id", workspace),
        ("mxv.app", app),
        (label, object),
    ] {
        if !value.is_empty() {
            labels.insert(key.to_owned(), json!(value));
        }
    }
    serde_json::Value::Object(labels).to_string()
}

/// Returns the labels of the scope's container `service`.
fn container_labels(workspace: &str, app: &str, service: &str) -> String {
    printed_labels(workspace, app, "mxv.container", service)
}

/// Returns the labels of the scope's volume `volume`.
fn volume_labels(workspace: &str, app: &str, volume: &str) -> String {
    printed_labels(workspace, app, "mxv.volume", volume)
}

fn scope(app: &str) -> Scope {
    Scope::app(
        Identity {
            labels: LabelPrefix::mxv(),
            id: WorkspaceId::try_from(WORKSPACE.to_owned()).unwrap(),
            run_record: RUN_RECORD.into(),
        },
        &AppName::try_from(app.to_owned()).unwrap(),
    )
}

#[test]
fn a_scope_owns_only_objects_whose_labels_name_its_workspace_app_and_object() {
    let scope = scope("reading-list");
    let owns = |labels: &str| scope.owns(labels, Label::Container, "db");
    assert!(owns(&container_labels(WORKSPACE, "reading-list", "db")));
    assert!(!owns("null"));
    assert!(!owns("{}"));
    assert!(!owns(""));
    assert!(!owns(&container_labels(WORKSPACE, "reading-list", "cache")));
    assert!(!owns(&container_labels(WORKSPACE, "reading", "db")));
    assert!(!owns(&container_labels(
        "fedcba9876543210fedcba9876543210",
        "reading-list",
        "db"
    )));
    assert!(!owns(&printed_labels(
        WORKSPACE,
        "reading-list",
        "mxv.volume",
        "db"
    )));
}

#[test]
fn a_scope_owns_no_container_or_volume_whose_run_record_label_names_another_state_directory() {
    let scope = scope("reading-list");
    for (label, key, object) in [
        (Label::Container, "mxv.container", "db"),
        (Label::Volume, "mxv.volume", "data"),
    ] {
        let labels = |run_record: &str| {
            printed_labels_of(run_record, WORKSPACE, "reading-list", key, object)
        };
        assert!(scope.owns(&labels(RUN_RECORD), label, object));
        for foreign in [
            "/other/state/phase/runs/record.json",
            "/state/phase/runs/record.json ",
            "/state/phase/runs/record.json/",
            "state/phase/runs/record.json",
            "",
        ] {
            assert!(
                !scope.owns(&labels(foreign), label, object),
                "{key}: {foreign:?}"
            );
        }
    }
}

#[test]
fn a_scope_owns_no_object_whose_label_values_differ_by_a_tab_or_a_space() {
    let scope = scope("reading-list");
    let owns = |labels: &str| scope.owns(labels, Label::Container, "db");
    // A value that holds tabs cannot stand in for the other labels.
    assert!(!owns(&printed_labels(
        &format!("{WORKSPACE}\treading-list\tdb"),
        "",
        "mxv.container",
        ""
    )));
    assert!(!owns(&container_labels(
        &format!("{WORKSPACE} "),
        "reading-list",
        "db"
    )));
    assert!(!owns(&container_labels(WORKSPACE, " reading-list", "db")));
    assert!(!owns(&container_labels(WORKSPACE, "reading-list", "db\n")));
}

#[test]
fn docker_states_parse_into_dockers_exact_status_or_exited_with_dockers_code() {
    assert_eq!(
        ContainerState::parse("running 0\n"),
        ContainerState::Running
    );
    assert_eq!(ContainerState::parse("paused 0"), ContainerState::Paused);
    assert_eq!(
        ContainerState::parse("restarting 1"),
        ContainerState::Restarting
    );
    assert_eq!(ContainerState::parse("created 0"), ContainerState::Created);
    assert_eq!(
        ContainerState::parse("exited 137"),
        ContainerState::Exited(137)
    );
    assert_eq!(ContainerState::parse("dead 3"), ContainerState::Exited(3));
    assert_eq!(ContainerState::parse("removing 0"), ContainerState::Unknown);
    assert_eq!(ContainerState::parse("exited"), ContainerState::Unknown);
    assert_eq!(ContainerState::parse("exited x"), ContainerState::Unknown);
    assert_eq!(ContainerState::parse("frozen 0"), ContainerState::Unknown);
    assert_eq!(ContainerState::parse(""), ContainerState::Unknown);
}

#[test]
fn only_a_running_or_paused_container_takes_a_stop_signal_and_a_restarting_one_is_up() {
    let states = [
        ContainerState::Running,
        ContainerState::Paused,
        ContainerState::Restarting,
        ContainerState::Created,
        ContainerState::Exited(0),
        ContainerState::Unknown,
    ];
    let runs: Vec<bool> = states.iter().map(|state| state.runs()).collect();
    assert_eq!(runs, [true, true, false, false, false, false]);
    let up: Vec<bool> = states.iter().map(|state| state.is_up()).collect();
    assert_eq!(up, [true, true, true, false, false, false]);
}

#[test]
fn only_the_daemons_answer_that_an_object_does_not_exist_counts_as_missing() {
    // What docker 29 prints for each kind of object that its daemon does
    // not have.
    for said in [
        "Error response from daemon: No such container: phase-nope",
        "Error response from daemon: get phase-nope: no such volume",
        "Error response from daemon: network phase-nope not found",
        "error: no such object: phase-nope",
        "Error: No such object: phase-nope",
        // `docker image inspect` of a tag that docker 29.8.2 does not have.
        "Error response from daemon: No such image: busybox:0.0.0-nope",
        // Other docker CLI versions print a missing image this way.
        "Error: No such image: busybox:0.0.0-nope",
    ] {
        assert!(says_missing(said), "{said}");
    }
    // A failure that is no answer about the object never counts as
    // missing, even when it says "not found".
    for said in [
        "Failed to initialize: unable to resolve docker endpoint: context \"nope\": context not found: open /home/agent/.docker/contexts/meta/0/meta.json: no such file or directory",
        "context \"nope\": context not found",
        "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
        "error during connect: Get \"http://%2Fvar%2Frun%2Fdocker.sock/v1.47/containers/x/json\": dial unix /var/run/docker.sock: connect: no such file or directory",
        "Error response from daemon: conflict: phase-nope is in use",
        "docker: unknown command: docker volume inspect: not found",
        "",
    ] {
        assert!(!says_missing(said), "{said}");
    }
}

#[test]
fn the_message_of_a_failed_docker_command_is_its_first_docker_or_error_line() {
    assert_eq!(
        message(
            "Unable to find image 'busybox:0' locally\ndocker: Error response from daemon: manifest unknown\n\nRun 'docker run --help' for more information\n"
        ),
        "\"docker: Error response from daemon: manifest unknown\""
    );
    assert_eq!(
        message("Error response from daemon: No such container: x\nmore\n"),
        "\"Error response from daemon: No such container: x\""
    );
    assert_eq!(message("first\nlast\n\n"), "\"last\"");
    assert_eq!(message(""), "");
}

#[test]
fn a_compose_up_that_finds_its_host_port_allocated_names_the_port() {
    assert_eq!(
        up_failure(
            "Container mxv-01234567-a.web  Starting\nError response from daemon: driver failed programming external connectivity on endpoint mxv-01234567-a.web (abc): Bind for 127.0.0.1:31005 failed: port is already allocated\n"
        ),
        UpFailure::PortAllocated(Some(31005))
    );
    assert_eq!(
        up_failure("Error response from daemon: port is already allocated\n"),
        UpFailure::PortAllocated(None)
    );
}

#[test]
fn a_compose_up_that_finds_no_free_address_pool_says_so() {
    assert_eq!(
        up_failure(
            "Error response from daemon: all predefined address pools have been fully subnetted\n"
        ),
        UpFailure::NoAddressPool
    );
    assert_eq!(up_failure("Error manifest unknown\n"), UpFailure::Other);
}

#[test]
fn a_service_name_is_a_manifest_name_and_never_holds_a_dot() {
    for good in ["db", "web-1", "a_b", "0cache"] {
        assert_eq!(ServiceName::new(good).unwrap(), good);
    }
    for bad in ["", "-db", "_db", "a.b", "a b", "db/1", "Ä", &"a".repeat(65)] {
        assert!(ServiceName::new(bad).is_err(), "{bad:?}");
    }
    assert!(ServiceName::new(&"a".repeat(64)).is_ok());
}

#[test]
fn a_volume_name_is_a_name_that_docker_accepts_and_never_reads_as_an_option() {
    for good in [
        "mxv-01234567-reading-list.data",
        "0f9e8d7c6b5a49382716051f0e9d8c7b6a594837261504f3e2d1c0b9a8978675",
        "ab",
    ] {
        assert_eq!(VolumeName::new(good).unwrap(), good);
    }
    for bad in ["", "a", "-ab", "--help", ".ab", "a b", "a/b", "a:b"] {
        assert!(VolumeName::new(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_container_id_is_64_lowercase_hex_digits() {
    assert_eq!(ContainerId::new(ID).unwrap(), ID);
    for bad in [
        "",
        "4f1c0a8e9b7d",
        &ID.to_uppercase(),
        &format!("{ID}0"),
        &format!("-{}", &ID[1..]),
        &format!("g{}", &ID[1..]),
        "mxv-01234567-reading-list.db",
    ] {
        assert!(ContainerId::new(bad).is_err(), "{bad:?}");
    }
}

/// Returns what `docker container inspect` prints for a container whose
/// labels print as `labels`.
fn printed_container(labels: &str) -> String {
    format!("{labels}\n{ID}\nexited 3\n2026-11-04T10:00:00.000000000Z\n0\n\"\"\n")
}

#[test]
fn a_container_handle_is_minted_for_labels_that_name_its_workspace_app_and_service() {
    let scope = scope("reading-list");
    let inspected = mint_container(
        &scope,
        &service("db"),
        ID,
        &printed_container(&container_labels(WORKSPACE, "reading-list", "db")),
    )
    .unwrap();
    assert_eq!(inspected.container.service(), &service("db"));
    assert_eq!(inspected.container.id(), &ContainerId::new(ID).unwrap());
    assert_eq!(inspected.state, ContainerState::Exited(3));
    assert_eq!(inspected.started, "2026-11-04T10:00:00.000000000Z");
}

#[test]
fn no_container_handle_is_minted_for_labels_of_another_workspace_or_service() {
    let scope = scope("reading-list");
    for labels in [
        "null".to_owned(),
        container_labels(WORKSPACE, "reading-list", "cache"),
        container_labels(WORKSPACE, "reading", "db"),
        container_labels("fedcba9876543210fedcba9876543210", "reading-list", "db"),
    ] {
        let minted = mint_container(
            &scope,
            &service("db"),
            "mxv-01234567-reading-list.db",
            &printed_container(&labels),
        );
        assert!(
            matches!(
                &minted,
                Err(Error::Foreign { kind: "container", name })
                    if name == "mxv-01234567-reading-list.db"
            ),
            "{labels:?}: {minted:?}"
        );
    }
}

#[test]
fn no_container_handle_is_minted_when_docker_prints_no_container_id() {
    let printed = format!(
        "{}\nnot-an-id\nrunning 0\n\n\n",
        container_labels(WORKSPACE, "reading-list", "db")
    );
    let minted = mint_container(&scope("reading-list"), &service("db"), ID, &printed);
    assert!(
        matches!(
            &minted,
            Err(Error::Failed {
                operation: "container inspect",
                ..
            })
        ),
        "{minted:?}"
    );
}

#[test]
fn a_named_volume_handle_is_minted_only_for_labels_that_name_its_workspace_and_volume() {
    let scope = scope("reading-list");
    let name = scope.volume_name(&key("data"));
    let printed = |labels: String| format!("{labels}\n");
    assert!(
        mint_volume(
            &scope,
            &name,
            &printed(volume_labels(WORKSPACE, "reading-list", "data"))
        )
        .is_ok()
    );
    for labels in [
        printed("null".to_owned()),
        printed(volume_labels(WORKSPACE, "reading-list", "other")),
        printed(volume_labels(
            "fedcba9876543210fedcba9876543210",
            "reading-list",
            "data",
        )),
        printed(container_labels(WORKSPACE, "reading-list", "data")),
        printed(printed_labels_of(
            "/other/state/phase/runs/record.json",
            WORKSPACE,
            "reading-list",
            "mxv.volume",
            "data",
        )),
    ] {
        let minted = mint_volume(&scope, &name, &labels);
        assert!(
            matches!(
                &minted,
                Err(Error::Foreign { kind: "volume", name })
                    if name == scope.volume_name(&key("data")).as_str()
            ),
            "{labels:?}: {minted:?}"
        );
    }
}

#[test]
fn no_named_volume_handle_is_minted_for_a_volume_without_a_name_of_the_scope() {
    let scope = scope("reading-list");
    for name in [
        "0f9e8d7c6b5a49382716051f0e9d8c7b6a594837261504f3e2d1c0b9a8978675",
        "mxv-01234567-reading.data",
        "mxv-fedcba98-reading-list.data",
    ] {
        let name = VolumeName::new(name).unwrap();
        // Labels that would name the volume do not make another volume
        // the scope's.
        let minted = mint_volume(
            &scope,
            &name,
            &format!("{}\n", volume_labels(WORKSPACE, "reading-list", "data")),
        );
        assert!(
            matches!(&minted, Err(Error::Foreign { kind: "volume", .. })),
            "{name}: {minted:?}"
        );
    }
}

#[test]
fn a_volume_key_follows_the_rule_of_a_service_name() {
    for good in ["data", "pg-data", "a_b"] {
        assert_eq!(VolumeKey::new(good).unwrap(), good);
    }
    for bad in ["", "-data", "a.b", "a b", "a/b", &"a".repeat(65)] {
        assert!(VolumeKey::new(bad).is_err(), "{bad:?}");
    }
}

/// The workspace id of the app scope's tests.
const WORKSPACE_ID: &str = "fedcba9876543210fedcba9876543210";

/// Returns the scope of the app `app` of the workspace [`WORKSPACE_ID`].
fn app_scope(app: &str) -> Scope {
    Scope::app(
        Identity {
            labels: LabelPrefix::mxv(),
            id: WORKSPACE_ID.parse().unwrap(),
            run_record: PathBuf::from(format!("/state/runs/{WORKSPACE_ID}.json")),
        },
        &app.parse().unwrap(),
    )
}

#[test]
fn an_app_scope_names_its_project_after_the_workspace_and_the_app_and_its_volumes_after_the_workspace()
 {
    let scope = app_scope("api");
    let project = scope.project();
    assert!(project.as_str().starts_with("phase-"), "{project}");
    assert!(project.as_str().ends_with("-api"), "{project}");
    assert_eq!(
        scope.container_name(&service("server")),
        format!("{project}.server").as_str()
    );
    let workspace = project.as_str().strip_suffix("-api").unwrap();
    assert_eq!(
        scope.volume_name(&key("data")),
        format!("{workspace}.data").as_str()
    );
    assert_eq!(
        app_scope("web").volume_name(&key("data")),
        scope.volume_name(&key("data"))
    );
    assert_ne!(app_scope("web").project(), project);
    let other = Scope::app(
        Identity {
            labels: LabelPrefix::mxv(),
            id: "0123456789abcdef0123456789abcdef".parse().unwrap(),
            run_record: PathBuf::from("/state/runs/other.json"),
        },
        &"api".parse().unwrap(),
    );
    assert_ne!(other.project(), project);
    assert_ne!(
        other.volume_name(&key("data")),
        scope.volume_name(&key("data"))
    );
}

/// Returns `labels` as a JSON object.
fn as_json(labels: &Labels) -> serde_json::Value {
    labels.iter().collect()
}

#[test]
fn an_app_scope_labels_a_container_with_the_workspace_id_run_record_and_app_and_a_volume_without_the_app()
 {
    let scope = app_scope("api");
    let run_record = format!("/state/runs/{WORKSPACE_ID}.json");
    assert_eq!(
        as_json(&scope.labels(Label::Container, "server")),
        json!({
            "mxv.workspace-id": WORKSPACE_ID,
            "mxv.run-record": run_record,
            "mxv.app": "api",
            "mxv.container": "server",
        })
    );
    assert_eq!(
        as_json(&scope.labels(Label::Volume, "data")),
        json!({
            "mxv.workspace-id": WORKSPACE_ID,
            "mxv.run-record": run_record,
            "mxv.volume": "data",
        })
    );
}

#[test]
fn an_app_scope_owns_a_container_of_its_workspace_app_and_process_and_a_volume_of_its_workspace() {
    let scope = app_scope("api");
    let run_record = format!("/state/runs/{WORKSPACE_ID}.json");
    let container = |workspace: &str, app: &str, process: &str| {
        json!({
            "mxv.workspace-id": workspace,
            "mxv.run-record": run_record,
            "mxv.app": app,
            "mxv.container": process,
        })
        .to_string()
    };
    assert!(scope.owns(
        &container(WORKSPACE_ID, "api", "server"),
        Label::Container,
        "server"
    ));
    assert!(!scope.owns(
        &container(WORKSPACE_ID, "web", "server"),
        Label::Container,
        "server"
    ));
    assert!(!scope.owns(
        &container(WORKSPACE_ID, "api", "worker"),
        Label::Container,
        "server"
    ));
    assert!(!scope.owns(
        &container("0123456789abcdef0123456789abcdef", "api", "server"),
        Label::Container,
        "server"
    ));
    assert!(!scope.owns(
        &container(&format!("{WORKSPACE_ID} "), "api", "server"),
        Label::Container,
        "server"
    ));
    assert!(!scope.owns(
        &container_labels(WORKSPACE, "reading-list", "server"),
        Label::Container,
        "server"
    ));
    let volume = json!({
        "mxv.workspace-id": WORKSPACE_ID,
        "mxv.run-record": run_record,
        "mxv.volume": "data",
    })
    .to_string();
    assert!(scope.owns(&volume, Label::Volume, "data"));
    assert!(app_scope("web").owns(&volume, Label::Volume, "data"));
    assert!(!scope.owns(&volume, Label::Volume, "cache"));
}

#[test]
fn a_containers_stop_timeout_is_read_alone_and_is_none_when_docker_omits_it() {
    assert_eq!(
        STOP_TIMEOUT_FORMAT,
        "{{json (index .Config \"StopTimeout\")}}"
    );
    assert_eq!(stop_timeout_of("3\n"), Some(3));
    assert_eq!(stop_timeout_of("null\n"), None);
    assert_eq!(stop_timeout_of("not json"), None);
}

#[test]
fn an_inspection_keeps_dockers_exact_status_and_restart_count() {
    let scope = scope("reading-list");
    let labels = container_labels(WORKSPACE, "reading-list", "db");
    let printed =
        format!("{labels}\n{ID}\nrestarting 1\n2026-11-04T10:00:00.000000000Z\n4\n\"\"\n");
    let inspected = mint_container(&scope, &service("db"), ID, &printed).unwrap();
    assert_eq!(inspected.state, ContainerState::Restarting);
    assert_eq!(inspected.restarts, 4);

    let printed = format!("{labels}\n{ID}\nrunning 0\n2026-11-04T10:00:00.000000000Z\n0\n\"\"\n");
    let inspected = mint_container(&scope, &service("db"), ID, &printed).unwrap();
    assert_eq!(inspected.state, ContainerState::Running);
    assert_eq!(inspected.restarts, 0);

    let printed = format!("{labels}\n{ID}\npaused 0\n2026-11-04T10:00:00.000000000Z\n0\n\"\"\n");
    let inspected = mint_container(&scope, &service("db"), ID, &printed).unwrap();
    assert_eq!(inspected.state, ContainerState::Paused);
}

#[test]
fn an_inspection_tells_a_container_with_secret_files_by_its_secrets_label() {
    let scope = scope("reading-list");
    let plain = container_labels(WORKSPACE, "reading-list", "db");
    let mut labeled: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&plain).unwrap();
    labeled.insert("mxv.secrets".to_owned(), json!("files"));
    let labeled = serde_json::Value::Object(labeled).to_string();
    let printed = |labels: &str| {
        format!("{labels}\n{ID}\nrunning 0\n2026-11-04T10:00:00.000000000Z\n0\n\"\"\n")
    };

    let with_files = mint_container(&scope, &service("db"), ID, &printed(&labeled)).unwrap();
    let without = mint_container(&scope, &service("db"), ID, &printed(&plain)).unwrap();

    assert!(with_files.files);
    assert!(!without.files);
}

#[test]
fn an_inspection_keeps_the_user_that_the_container_was_created_with() {
    let scope = scope("reading-list");
    let labels = container_labels(WORKSPACE, "reading-list", "db");
    let printed = |user: &str| {
        format!("{labels}\n{ID}\nrunning 0\n2026-11-04T10:00:00.000000000Z\n0\n{user}\n")
    };

    let named = mint_container(&scope, &service("db"), ID, &printed("\"1000:1000\"")).unwrap();
    let root = mint_container(&scope, &service("db"), ID, &printed("\"\"")).unwrap();

    assert_eq!(named.user, "1000:1000");
    assert_eq!(root.user, "");
    for unreadable in ["", "1000", "null"] {
        let failed = mint_container(&scope, &service("db"), ID, &printed(unreadable));
        match failed {
            Err(error) => assert_eq!(error.cause(), DockerCause::Unexpected, "{unreadable}"),
            Ok(inspected) => panic!("{unreadable}: {inspected:?}"),
        }
    }
}

#[test]
fn a_command_whose_caller_cancels_stops_at_once_as_cancelled() {
    let cancel = Cancel::new();
    cancel.cancel();
    let began = now();
    let ended = run_program_until(
        "sleep".as_ref(),
        ["30"],
        "sleep",
        Duration::from_secs(60),
        &cancel,
    );
    assert!(
        matches!(ended, Err(Error::Cancelled { operation: "sleep" })),
        "{:?}",
        ended.err()
    );
    assert!(now() - began < Duration::from_secs(5));
}

#[test]
fn a_command_that_misses_its_deadline_is_stopped_as_failed() {
    let began = now();
    let ended = run_program_until(
        "sleep".as_ref(),
        ["30"],
        "sleep",
        Duration::from_millis(200),
        &Cancel::new(),
    );
    assert!(
        matches!(ended, Err(Error::Failed { .. })),
        "{:?}",
        ended.err()
    );
    assert_eq!(
        ended.err().map(|error| error.cause()),
        Some(DockerCause::TimedOut)
    );
    assert!(now() - began < Duration::from_secs(5));
}

#[test]
fn a_cancelled_command_has_the_cancelled_cause() {
    let cancel = Cancel::new();
    cancel.cancel();
    let ended = run_program_until(
        "sleep".as_ref(),
        ["30"],
        "sleep",
        Duration::from_secs(60),
        &cancel,
    );
    assert_eq!(
        ended.err().map(|error| error.cause()),
        Some(DockerCause::Cancelled)
    );
}

#[test]
fn a_program_that_is_not_found_has_the_docker_missing_cause() {
    let ended = run_program_until(
        "/nonexistent/docker".as_ref(),
        ["version"],
        "version",
        Duration::from_secs(5),
        &Cancel::new(),
    );
    let error = ended.err().unwrap();
    assert!(matches!(error, Error::Missing { .. }), "{error:?}");
    assert_eq!(error.cause(), DockerCause::DockerMissing);
    assert_eq!(error.to_string(), "docker is not installed");
}

#[test]
fn a_program_that_cannot_start_for_another_reason_has_the_unexpected_cause() {
    let dir = tempfile::tempdir().unwrap();
    let ended = run_program_until(
        dir.path().as_os_str(),
        ["version"],
        "version",
        Duration::from_secs(5),
        &Cancel::new(),
    );
    let error = ended.err().unwrap();
    assert!(matches!(error, Error::Failed { .. }), "{error:?}");
    assert_eq!(error.cause(), DockerCause::Unexpected);
}

#[test]
fn each_container_error_has_the_cause_of_its_kind() {
    let message = || "Error response from daemon: test".to_owned();
    let cases = [
        (
            Error::Missing {
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            },
            DockerCause::DockerMissing,
        ),
        (
            Error::ComposeMissing { message: message() },
            DockerCause::ComposeMissing,
        ),
        (
            Error::NoAddressPool {
                message: message(),
                docker_line: None,
            },
            DockerCause::NoAddressPool,
        ),
        (
            Error::Unavailable {
                message: message(),
                docker_line: None,
            },
            DockerCause::DaemonUnavailable,
        ),
        (
            Error::failed("compose up", Some("db"), message()),
            DockerCause::Refused,
        ),
        (
            Error::timed_out("compose up", "docker did not finish within 1 seconds"),
            DockerCause::TimedOut,
        ),
        (
            Error::unexpected("scope check", None, "the scope does not match"),
            DockerCause::Unexpected,
        ),
        (
            Error::Cancelled { operation: "pull" },
            DockerCause::Cancelled,
        ),
        (
            Error::Foreign {
                kind: "volume",
                name: "phase-db.data".to_owned(),
            },
            DockerCause::Foreign,
        ),
        (
            Error::Unreadable {
                path: PathBuf::from("/run-dir"),
                source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            },
            DockerCause::Unexpected,
        ),
    ];
    for (error, cause) in cases {
        assert_eq!(error.cause(), cause, "{error:?}");
    }
}

#[test]
fn a_pull_that_docker_refuses_has_the_pull_failed_cause_and_its_text_stays() {
    let refused = Error::failed("pull", None, "Error response from daemon: manifest unknown");
    let text = refused.to_string();
    let pulled = refused.in_pull();
    assert_eq!(pulled.cause(), DockerCause::PullFailed);
    assert_eq!(pulled.to_string(), text);
    assert_eq!(
        text,
        "docker pull failed: Error response from daemon: manifest unknown"
    );
}

#[test]
fn a_pull_that_fails_for_another_reason_keeps_its_cause() {
    for (error, cause) in [
        (
            Error::timed_out("pull", "docker did not finish within 1 seconds"),
            DockerCause::TimedOut,
        ),
        (
            Error::Cancelled { operation: "pull" },
            DockerCause::Cancelled,
        ),
        (
            Error::Unavailable {
                message: "Cannot connect to the Docker daemon".to_owned(),
                docker_line: None,
            },
            DockerCause::DaemonUnavailable,
        ),
    ] {
        assert_eq!(error.in_pull().cause(), cause);
    }
}

#[test]
fn the_failure_constructors_keep_the_text_of_a_failure() {
    assert_eq!(
        Error::timed_out("stop", "docker did not finish within 3 seconds").to_string(),
        "docker stop failed: docker did not finish within 3 seconds"
    );
    assert_eq!(
        Error::unexpected("scope check", Some("db"), "the scope does not match").to_string(),
        "docker scope check failed for the container \"db\": the scope does not match"
    );
}

/// An environment that holds `MODE`, with a test value.
struct ModeOnly;

impl crate::env::AppliedEnvironment for ModeOnly {
    fn names(&self) -> std::collections::BTreeSet<String> {
        ["MODE".to_owned()].into()
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(
        &self,
        command: &mut std::process::Command,
        reference: &dyn Fn(&str) -> Option<String>,
    ) {
        if let Some(name) = reference("MODE") {
            command.env(name, "test-mode");
        }
    }
}

#[test]
fn a_compose_child_inherits_no_private_name_and_receives_only_its_own_values() {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command that it never starts, to read its variables"
    )]
    let mut command = std::process::Command::new("docker");
    let cleared = ["MXV_ENV_0_0".to_owned(), "MXV_ENV_1_0".to_owned()];
    let refer = |name: &str| (name == "MODE").then(|| "MXV_ENV_0_0".to_owned());
    Referenced {
        environment: &ModeOnly,
        reference: &refer,
        cleared: &cleared,
    }
    .set_on(&mut command);
    let envs: BTreeMap<String, Option<String>> = command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(envs["MXV_ENV_0_0"], Some("test-mode".to_owned()));
    assert_eq!(envs["MXV_ENV_1_0"], None);
}

#[test]
fn a_port_answers_only_when_its_connection_stays_open_for_the_full_hold_and_not_once_cancelled() {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let port = listener.local_addr().unwrap().port();
    let began = now();
    assert!(!crate::engine::container::answers_within(
        port,
        Duration::from_millis(250),
        &Cancel::new()
    ));
    assert!(now() - began < Duration::from_millis(300));
    let began = now();
    assert!(crate::engine::container::answers_within(
        port,
        crate::plan::probe::LEAST_PUBLISHED_PROBE_TIMEOUT,
        &Cancel::new()
    ));
    assert!(now() - began >= Duration::from_millis(300));
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(!crate::engine::container::answers_within(
        port,
        Duration::from_secs(1),
        &cancel
    ));
    drop(listener);
}

#[test]
fn the_literal_text_of_an_images_user_and_its_parts_is_replaced_in_composes_output() {
    let stderr = "Error response from daemon: unable to find group my \u{1b}[31mgroup: no matching entries in group file\n";

    let cleaned = without_image_user(stderr, Some("app:my \u{1b}[31mgroup"));

    assert_eq!(
        cleaned,
        "Error response from daemon: unable to find group <the image's USER>: no matching entries in group file\n"
    );
}

#[test]
fn a_compose_failure_phrase_in_an_images_user_chooses_no_failure_class() {
    for phrase in [
        "all predefined address pools have been fully subnetted",
        "port is already allocated",
    ] {
        let user = format!("x {phrase}");
        let stderr = format!(
            "Error response from daemon: unable to find user {user}: no matching entries in passwd file\n"
        );

        assert_eq!(
            up_failure(&without_image_user(&stderr, Some(&user))),
            UpFailure::Other
        );
    }
}

#[test]
fn a_numeric_user_or_a_user_inside_a_longer_word_leaves_composes_output_alone() {
    let stderr = "Bind for 127.0.0.1:1000 failed: port is already allocated\n";

    let numeric = without_image_user(stderr, Some("1000:1000"));
    let letter = without_image_user(stderr, Some("e"));

    assert_eq!(numeric, stderr);
    assert_eq!(letter, stderr);
    assert_eq!(up_failure(&numeric), UpFailure::PortAllocated(Some(1000)));
}

#[test]
fn a_user_that_phase_could_not_read_keeps_none_of_dockers_lines() {
    let stderr = "Error response from daemon: unable to find user secret: no matching entries in passwd file\n";

    let cleaned = without_image_user(stderr, None);

    assert!(!cleaned.contains("secret"), "{cleaned}");
    assert_eq!(compose_docker_line(&cleaned), None);
    assert_eq!(up_failure(&cleaned), UpFailure::Other);
}

#[test]
fn only_the_field_docker_quotes_is_replaced_for_a_user_with_a_third_field() {
    let stderr = "Error response from daemon: unable to find group evil: no matching entries in group file\n";

    let cleaned = without_image_user(stderr, Some("1000:evil:tail"));

    assert_eq!(
        cleaned,
        "Error response from daemon: unable to find group <the image's USER>: no matching entries in group file\n"
    );
}

#[test]
fn a_user_that_is_a_word_of_dockers_sentence_leaves_the_sentence_and_its_failure_class() {
    let conflict = "Bind for 127.0.0.1:8080 failed: port is already allocated\n";
    let group = "Error response from daemon: unable to find group nosuchgroup: no matching entries in group file\n";

    let port = without_image_user(conflict, Some("port"));
    let daemon = without_image_user(group, Some("daemon:nosuchgroup"));

    assert_eq!(port, conflict);
    assert_eq!(up_failure(&port), UpFailure::PortAllocated(Some(8080)));
    assert_eq!(
        daemon,
        "Error response from daemon: unable to find group <the image's USER>: no matching entries in group file\n"
    );
    assert!(compose_docker_line(&daemon).is_some());
}

#[test]
fn a_user_with_text_no_sentence_of_docker_holds_is_replaced_wherever_it_appears() {
    let user = "ev\u{1b}[31mil";
    let stderr = format!("something about {user} elsewhere\n");

    assert_eq!(
        without_image_user(&stderr, Some(user)),
        "something about <the image's USER> elsewhere\n"
    );
}

#[test]
fn a_quoted_user_with_no_end_hides_the_rest_of_the_output() {
    assert_eq!(
        without_image_user("unable to find user evil text", Some("evil text")),
        "unable to find user <the image's USER>"
    );
    assert_eq!(
        without_image_user("unable to find user other", Some("evil")),
        "unable to find user <the image's USER>"
    );
}

#[test]
fn a_label_prefix_is_a_lowercase_name_of_at_most_32_bytes_followed_by_a_dot() {
    assert_eq!(LabelPrefix::mxv().as_str(), "mxv.");
    assert_eq!(LabelPrefix::new("mxv").unwrap(), LabelPrefix::mxv());
    assert_eq!(
        LabelPrefix::new("example-2").unwrap().as_str(),
        "example-2."
    );
    assert_eq!(LabelPrefix::default(), LabelPrefix::mxv());
    let longest = "a".repeat(LabelPrefix::MOST_NAME_BYTES);
    assert!(LabelPrefix::new(&longest).is_ok());
    for bad in [
        "",
        "Example",
        "2example",
        "-example",
        "ex.ample",
        "ex ample",
        "ex/ample",
        &"a".repeat(LabelPrefix::MOST_NAME_BYTES + 1),
    ] {
        assert!(LabelPrefix::new(bad).is_err(), "{bad:?}");
    }
    assert_eq!(
        LabelPrefix::new("2x").unwrap_err().to_string(),
        "the label prefix \"2x\" is refused: a label prefix is 1 to 32 bytes of lowercase ASCII letters, digits and `-`, starting with a letter"
    );
}

#[test]
fn a_scope_under_another_label_prefix_labels_its_objects_with_that_prefix_and_owns_none_of_mxvs() {
    let identity = |labels: LabelPrefix| Identity {
        labels,
        id: WORKSPACE_ID.parse().unwrap(),
        run_record: PathBuf::from(format!("/state/runs/{WORKSPACE_ID}.json")),
    };
    let app = "api".parse().unwrap();
    let example = Scope::app(identity(LabelPrefix::new("example").unwrap()), &app);
    let mxv = Scope::app(identity(LabelPrefix::mxv()), &app);
    let run_record = format!("/state/runs/{WORKSPACE_ID}.json");

    let labels = as_json(&example.labels(Label::Container, "server"));
    assert_eq!(
        labels,
        json!({
            "example.workspace-id": WORKSPACE_ID,
            "example.run-record": run_record,
            "example.app": "api",
            "example.container": "server",
        })
    );
    assert_eq!(
        example.helper_labels(Some(&key("data"))),
        BTreeMap::from([
            ("example.app".to_owned(), "api".to_owned()),
            ("example.role".to_owned(), "volume-owner".to_owned()),
            ("example.run-record".to_owned(), run_record.clone()),
            ("example.volume".to_owned(), "data".to_owned()),
            ("example.workspace-id".to_owned(), WORKSPACE_ID.to_owned()),
        ])
    );
    let printed = labels.to_string();
    assert!(example.owns(&printed, Label::Container, "server"));
    assert!(!mxv.owns(&printed, Label::Container, "server"));
    let theirs = as_json(&mxv.labels(Label::Volume, "data")).to_string();
    assert!(mxv.owns(&theirs, Label::Volume, "data"));
    assert!(!example.owns(&theirs, Label::Volume, "data"));
}
