use std::path::Path;

use crumbkit::{Call, Failure, Recovery, Then};
use multiverse::Waited;

use super::{RunFailure, binds_recovery, change_binds, joined};

#[test]
fn joined_lists_one_two_and_three_names_as_a_person_writes_them() {
    assert_eq!(joined(&[]), "");
    assert_eq!(joined(&["AUTH_URL"]), "AUTH_URL");
    assert_eq!(
        joined(&["AUTH_URL", "LEDGER_URL"]),
        "AUTH_URL and LEDGER_URL"
    );
    assert_eq!(
        joined(&["AUTH_URL", "LEDGER_URL", "SHELF_URL"]),
        "AUTH_URL, LEDGER_URL and SHELF_URL"
    );
}

#[test]
fn the_recovery_of_one_bind_names_its_variable_and_its_starmap_file() {
    assert_eq!(
        change_binds(&["AUTH_URL"]),
        "change the bind of AUTH_URL in the starmap file"
    );
}

#[test]
fn the_recovery_of_several_binds_names_each_variable_in_order() {
    assert_eq!(
        change_binds(&["LEDGER_URL", "AUTH_URL"]),
        "change the binds of LEDGER_URL and AUTH_URL in their starmap files"
    );
}

#[test]
fn the_recovery_names_a_variable_that_several_processes_bind_once() {
    assert_eq!(
        change_binds(&["AUTH_URL", "AUTH_URL", "AUTH_URL"]),
        "change the binds of AUTH_URL in their starmap files"
    );
    assert_eq!(
        change_binds(&["AUTH_URL", "LEDGER_URL", "AUTH_URL"]),
        "change the binds of AUTH_URL and LEDGER_URL in their starmap files"
    );
}

/// Returns the words of `mxv add -w drive --repo <origin>`.
fn add(origin: &str) -> Call {
    Call::typed(
        ["add", "-w", "drive", "--repo", origin]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )
}

#[test]
fn binds_with_no_repository_keep_the_hint() {
    let Recovery::Hint(hint) = binds_recovery("drive", &[("AUTH_URL", None)]) else {
        panic!("not a hint");
    };
    assert!(
        hint.starts_with("change the bind of AUTH_URL in the starmap file"),
        "{hint}"
    );
}

#[test]
fn one_missing_repository_is_added_with_mxv_add() {
    assert_eq!(
        binds_recovery(
            "drive",
            &[(
                "DISPATCHER_URL",
                Some("github.com/acme/dispatcher".to_owned())
            )]
        ),
        Recovery::Run(add("github.com/acme/dispatcher"))
    );
}

#[test]
fn two_binds_that_name_one_repository_add_it_once() {
    assert_eq!(
        binds_recovery(
            "drive",
            &[
                (
                    "DISPATCHER_URL",
                    Some("github.com/acme/dispatcher".to_owned())
                ),
                (
                    "DISPATCHER_PORT",
                    Some("github.com/acme/dispatcher".to_owned())
                ),
            ]
        ),
        Recovery::Run(add("github.com/acme/dispatcher"))
    );
}

#[test]
fn two_missing_repositories_are_added_one_after_the_other() {
    assert_eq!(
        binds_recovery(
            "drive",
            &[
                (
                    "DISPATCHER_URL",
                    Some("github.com/acme/dispatcher".to_owned())
                ),
                ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
            ]
        ),
        Recovery::after(
            "run `mxv add -w drive --repo github.com/acme/dispatcher`",
            Then::Run(add("github.com/acme/agent"))
        )
    );
}

#[test]
fn a_bind_wrong_for_another_reason_keeps_its_change_beside_mxv_add() {
    assert_eq!(
        binds_recovery(
            "drive",
            &[
                ("CATALOGUE_URL", None),
                (
                    "DISPATCHER_URL",
                    Some("github.com/acme/dispatcher".to_owned())
                ),
            ]
        ),
        Recovery::after(
            "change the bind of CATALOGUE_URL in the starmap file, as each cause names",
            Then::Run(add("github.com/acme/dispatcher"))
        )
    );
}

#[test]
fn an_https_origin_is_added_with_mxv_add_and_no_repair_about_a_password() {
    assert_eq!(
        binds_recovery(
            "drive",
            &[(
                "LEDGER_URL",
                Some("https://github.com/acme/ledger".to_owned())
            )]
        ),
        Recovery::Run(add("https://github.com/acme/ledger"))
    );
}

#[test]
fn the_recovery_of_a_cluster_of_another_major_names_remove_and_the_directory_to_delete() {
    let Recovery::Hint(hint) =
        super::unrunnable_recovery(&multiverse::UnrunnableKind::ClusterVersion, "drive")
    else {
        panic!("not a hint");
    };
    assert!(hint.contains("mxv remove drive"), "{hint}");
    assert!(hint.contains("mxv down -w drive"), "{hint}");
    assert!(hint.contains("delete the cluster's directory"), "{hint}");
}

#[test]
fn the_recovery_of_an_unreadable_cluster_names_pg_version_and_the_directory_to_delete() {
    let Recovery::Hint(hint) =
        super::unrunnable_recovery(&multiverse::UnrunnableKind::ClusterUnreadable, "drive")
    else {
        panic!("not a hint");
    };
    assert!(hint.contains("PG_VERSION"), "{hint}");
    assert!(hint.contains("mxv down -w drive"), "{hint}");
    assert!(hint.contains("delete the cluster's directory"), "{hint}");
    assert_eq!(
        super::unrunnable_code(&multiverse::UnrunnableKind::ClusterUnreadable),
        crate::POSTGRES_CLUSTER_UNREADABLE
    );
}

#[test]
fn a_mariadb_mysqld_has_the_wrong_server_code_and_the_install_hint() {
    let kind = multiverse::UnrunnableKind::HostBinary {
        code: multiverse::host_binary::BinaryRefusalCode::WrongServer,
        program: "mysqld",
    };
    assert_eq!(
        super::unrunnable_code(&kind),
        crate::SERVICE_BINARY_WRONG_SERVER
    );
    let Recovery::Hint(hint) = super::unrunnable_recovery(&kind, "shop") else {
        panic!("not a hint");
    };
    assert!(hint.contains("install mysqld"), "{hint}");
}

#[test]
fn a_long_mysql_socket_path_is_recovered_with_a_shorter_data_home() {
    let kind = multiverse::UnrunnableKind::MysqlSocketPath;
    assert_eq!(super::unrunnable_code(&kind), crate::MYSQL_SOCKET_PATH);
    let Recovery::Hint(hint) = super::unrunnable_recovery(&kind, "shop") else {
        panic!("not a hint");
    };
    assert!(hint.contains("XDG_DATA_HOME"), "{hint}");
}

#[test]
fn an_unreadable_mysql_data_directory_names_down_and_the_directory_to_delete() {
    let kind = multiverse::UnrunnableKind::MysqlDataUnreadable;
    assert_eq!(super::unrunnable_code(&kind), crate::MYSQL_DATA_UNREADABLE);
    let Recovery::Hint(hint) = super::unrunnable_recovery(&kind, "shop") else {
        panic!("not a hint");
    };
    assert!(hint.contains("mxv down -w shop"), "{hint}");
    assert!(hint.contains("loses the workspace's MySQL data"), "{hint}");
}

#[test]
fn each_origin_but_the_last_is_one_word_of_its_mxv_add() {
    use crate::command::testing::{
        UNPRINTABLE, VALUES, advice, check_read_back, leaves_out, words,
    };
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let recovery = binds_recovery(
            "drive",
            &[
                ("DISPATCHER_URL", Some(value.to_owned())),
                ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
            ],
        );
        let text = advice(&recovery);
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "mxv", value), "{text}");
            continue;
        }
        check_read_back(
            &text,
            &[words(&["mxv", "add", "-w", "drive", "--repo", value])],
        );
    }
}

#[test]
fn an_origin_that_no_command_line_prints_is_named_in_words_and_never_run() {
    use crate::command::testing::{UNPRINTABLE, leaves_out};
    for value in UNPRINTABLE {
        let origin = Some(value.to_owned());
        let instead = "run mxv add with the origin a\\u{";
        for binds in [
            vec![("DISPATCHER_URL", origin.clone())],
            vec![("LEDGER_URL", None), ("DISPATCHER_URL", origin.clone())],
        ] {
            let recovery = binds_recovery("drive", &binds);
            let Recovery::Hint(text) = &recovery else {
                panic!("{recovery:?} runs a command");
            };
            assert!(leaves_out(text, "mxv", value), "{text}");
            assert!(text.contains(instead), "{text}");
        }
        let recovery = binds_recovery(
            "drive",
            &[
                ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
                ("DISPATCHER_URL", origin.clone()),
            ],
        );
        let Recovery::After { repair, then } = &recovery else {
            panic!("{recovery:?} runs no mxv add of the agent");
        };
        assert!(leaves_out(repair, "mxv", value), "{repair}");
        assert!(repair.starts_with(instead), "{repair}");
        assert_eq!(*then, Then::Run(add("github.com/acme/agent")));
    }
}

#[test]
fn a_punctuated_origin_is_one_word_of_mxv_add() {
    use crate::command::testing::{advice, check_read_back, words};
    for value in ["a;echo two", "a\\';echo two;#"] {
        let recovery = binds_recovery(
            "drive",
            &[
                ("DISPATCHER_URL", Some(value.to_owned())),
                ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
            ],
        );
        check_read_back(
            &advice(&recovery),
            &[words(&["mxv", "add", "-w", "drive", "--repo", value])],
        );
    }
}

/// An origin with a backtick and more words after it.
const B: &str = "github.com/acme/a` echo two;echo '";

#[test]
fn an_origin_with_a_backtick_gets_no_mxv_add_and_prints_the_backtick_as_an_escape() {
    for binds in [
        vec![("DISPATCHER_URL", Some(B.to_owned()))],
        vec![
            ("DISPATCHER_URL", Some(B.to_owned())),
            ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
        ],
        vec![
            ("AGENT_PORT", Some("github.com/acme/agent".to_owned())),
            ("DISPATCHER_URL", Some(B.to_owned())),
        ],
    ] {
        let recovery = binds_recovery("drive", &binds);
        let text = if let Recovery::Hint(text) = &recovery {
            text.clone()
        } else if let Recovery::After { repair, then } = &recovery {
            assert_eq!(*then, Then::Run(add("github.com/acme/agent")));
            repair.clone()
        } else {
            panic!("{recovery:?} gives a command for the origin")
        };
        assert!(!text.contains("a` echo two"), "{text}");
        assert!(text.contains("a\\u{60} echo two;echo '"), "{text}");
    }
}

#[test]
fn a_oneshot_past_its_limit_is_named_with_the_limit_and_its_log_and_no_port() {
    let failure = RunFailure::NotReady {
        workspace: "drive".to_owned(),
        process: "app-seed".to_owned(),
        waited: Box::new(Waited::Exit),
        seconds: 60,
        log: Some(Path::new("/state/logs/drive/app-seed.main.log").into()),
    };

    assert_eq!(failure.code().as_str(), "mxv::process::not_ready");
    assert_eq!(
        failure.to_string(),
        "the oneshot app-seed did not exit within 60 seconds, the fixed limit of a oneshot, so mxv stopped it; its log is /state/logs/drive/app-seed.main.log"
    );
    let fields: Vec<&str> = failure.fields().iter().map(|field| field.name()).collect();
    assert_eq!(fields, ["workspace", "process", "timeout_seconds", "log"]);
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no advice");
    };
    assert!(
        hint.contains("`mxv logs -w drive app-seed` prints the log"),
        "{hint}"
    );
}
