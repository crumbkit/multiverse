use std::path::{Path, PathBuf};

use crumbkit::{Call, Failure, Recovery, Then};
use multiverse::host_binary::BinaryRefusalCode;
use multiverse::needs::{Check, CheckFailure, CheckFailures};
use multiverse::phase::StartedBy;
use multiverse::{
    AwsField, BindTarget, Consumer, HostSource, KeychainItem, ManifestError, ManifestProblem,
    MissingRepo, MysqlDatabaseProblem, NeedTarget, ProvidedBind, RefusedBind, RefusedBinds,
    RenamedVolume, RepoOrigin, SecretFailure, SecretProblem, SecretSource, SourceFailure,
    StarmapFound, UnrunnableKind, Waited,
};

use super::hints::{Missing, binds_steps, change_binds, joined};
use super::recovery::steps;
use super::secrets::Withheld;
use super::{Asking, Lacking, RunFailure, TaskCall};
use crate::failures::add::OWN_ADDRESS;
use crate::failures::steps::Steps;

mod task_secrets;

/// Returns `text` as an owned string.
fn owned(text: &str) -> String {
    text.to_owned()
}

/// Returns the run of the task and its words `words`, with no flag.
pub(crate) fn call(words: &[&str]) -> TaskCall {
    TaskCall {
        repo: None,
        no_services: false,
        now: false,
        words: words.iter().map(|&word| word.to_owned()).collect(),
    }
}

/// Returns the unit `web`.
fn web() -> Consumer {
    Consumer::Unit(owned("web"))
}

/// Returns the failure of each manifest problem, on a line and on none, for
/// a workspace and for none, with `text` in each value of the file.
fn manifests(text: &str) -> Vec<RunFailure> {
    let problems = || {
        let mysql = |checkout: Option<&str>, problem| ManifestProblem::MysqlDatabase {
            checkout: checkout.map(owned),
            service: owned(text),
            problem: Box::new(problem),
        };
        let name = || owned(text);
        vec![
            ManifestProblem::UnknownKey {
                key: Some(owned("prots")),
            },
            ManifestProblem::UnknownKey { key: None },
            ManifestProblem::Newer { version: 9 },
            ManifestProblem::Reserved {
                section: owned("jobs"),
            },
            ManifestProblem::Invalid {
                message: owned("the library"),
            },
            ManifestProblem::Unreadable {
                message: owned("the library"),
            },
            ManifestProblem::UnitName { name: name() },
            ManifestProblem::Unrunnable {
                message: owned("the library"),
            },
            ManifestProblem::NameClash {
                name: name(),
                other: "/w/web/mxv.toml".into(),
            },
            ManifestProblem::ServiceClash {
                name: owned("jobs"),
                message: owned("the library"),
            },
            ManifestProblem::StarmapFile {
                unit: name(),
                file: text.into(),
                found: StarmapFound::Missing,
            },
            ManifestProblem::PostgresNameTooLong {
                checkout: name(),
                service: owned("db"),
            },
            mysql(Some("app"), MysqlDatabaseProblem::TooLong { name: name() }),
            mysql(None, MysqlDatabaseProblem::TooLong { name: name() }),
            mysql(None, MysqlDatabaseProblem::System { name: name() }),
            mysql(
                None,
                MysqlDatabaseProblem::AccountClash {
                    name: name(),
                    other: name(),
                    account: name(),
                },
            ),
            ManifestProblem::NoCheckout {
                unit: name(),
                checkout: name(),
                name: name(),
            },
            ManifestProblem::NoCheckout {
                unit: owned("web"),
                checkout: owned("auth"),
                name: owned("api"),
            },
        ]
    };
    let mut cases = Vec::new();
    for workspace in [None, Some(owned("triage"))] {
        for line in [None, Some(4)] {
            cases.extend(problems().into_iter().map(|problem| RunFailure::Manifest {
                error: Box::new(ManifestError::new("/w/app/mxv.toml".into(), line, problem)),
                workspace: workspace.clone(),
            }));
        }
    }
    cases
}

/// Returns a plan of each kind that phase cannot run, with `text` in each
/// value of a file.
fn unrunnable(text: &str) -> Vec<RunFailure> {
    let bind = |variable: &str, origin: Option<&str>| RefusedBind {
        unit: owned("web"),
        variable: owned(variable),
        target: origin.map_or(BindTarget::Unread, |origin| {
            BindTarget::Need(Box::new(NeedTarget {
                name: owned("auth"),
                file: "/w/app/mxv.toml".into(),
                missing_repo: Some(MissingRepo {
                    origin: RepoOrigin::parse(origin).unwrap(),
                    in_workspace_manifest: false,
                }),
                deployed: None,
            }))
        }),
        reason: owned("the library names each value in quotation marks"),
        message: owned("the library names each value in quotation marks"),
    };
    let binds =
        |binds| UnrunnableKind::ProvidedUnknown(Box::new(RefusedBinds::sorted(binds).unwrap()));
    let (auth, ledger) = ("github.com/acme/auth", "github.com/acme/ledger");
    let mut kinds = vec![
        UnrunnableKind::Plan,
        binds(vec![bind("AUTH_URL", None)]),
        binds(vec![bind("AUTH_URL", Some(auth))]),
        binds(vec![
            bind("AUTH_URL", Some(auth)),
            bind("LEDGER_URL", Some(ledger)),
        ]),
        binds(vec![bind("AUTH_URL", Some(auth)), bind("SHELF_URL", None)]),
        UnrunnableKind::ProvidedUnassigned(Box::new(ProvidedBind {
            variable: owned("API_URL"),
            app: owned("api"),
            port: owned("http"),
        })),
        UnrunnableKind::StarmapInvalid {
            file: Some(text.into()),
        },
        UnrunnableKind::StarmapInvalid { file: None },
        UnrunnableKind::Check(Box::new(
            CheckFailures::of(vec![CheckFailure::new(
                Check::RequiredMet,
                owned("web"),
                Some(owned("API_URL")),
                owned("is unset"),
            )])
            .unwrap(),
        )),
        UnrunnableKind::ClusterVersion,
        UnrunnableKind::ClusterUnreadable,
        UnrunnableKind::ExtensionMissing,
        UnrunnableKind::MysqlSocketPath,
        UnrunnableKind::MysqlDataUnreadable,
        UnrunnableKind::TaskSecret {
            variable: owned("API_TOKEN"),
            file: Some(text.into()),
        },
        UnrunnableKind::TaskSecret {
            variable: owned("API_TOKEN"),
            file: None,
        },
    ];
    kinds.extend(
        [
            BinaryRefusalCode::Missing,
            BinaryRefusalCode::TooOld,
            BinaryRefusalCode::WrongServer,
            BinaryRefusalCode::NoSandbox,
        ]
        .map(|code| UnrunnableKind::HostBinary {
            code,
            program: "mysqld",
        }),
    );
    kinds
        .into_iter()
        .map(|kind| RunFailure::Unrunnable {
            kind: Box::new(kind),
            workspace: owned("triage"),
            unit: Some(owned("web")),
            message: owned("the library"),
            mise_task: None,
            now: false,
        })
        .collect()
}

/// Returns a unit that did not start for each reason that a secret has no
/// value, with `text` in each value that a repository gives.
fn secrets(text: &str) -> Vec<RunFailure> {
    let reference = || SecretSource::Reference {
        store: owned("1password"),
        reference: owned(text),
    };
    let unavailable = || SecretProblem::Unavailable {
        reason: owned("the secret store is locked"),
    };
    let failure = |source, problem| {
        let mut failure = SecretFailure::new(web(), owned("API_TOKEN"), source, problem);
        failure.file = PathBuf::from(text);
        failure
    };
    let github = || {
        SecretSource::Host(HostSource::GithubLogin {
            host: owned("github.com"),
        })
    };
    let aws = SecretSource::Host(HostSource::AwsProfile {
        profile: owned("deploy"),
        field: AwsField::SessionToken,
    });
    let env = SecretSource::Host(HostSource::Env {
        variable: owned("NPM_TOKEN"),
    });
    let mut table = failure(reference(), unavailable());
    table.sign_in_table = Some(owned("api_token"));
    let mut saved = failure(SecretSource::Saved, unavailable());
    saved.keychain = Some(KeychainItem::new(
        owned("starmap.mxv-1f"),
        owned("web/API_TOKEN"),
    ));
    let mut cases: Vec<(SecretFailure, Option<String>)> = vec![
        (table.clone(), None),
        (table.clone(), Some(owned("op signin"))),
        // No step prints these two as the person approved them.
        (table.clone(), Some(owned("op signin `whoami`"))),
        (table.clone(), Some(owned("op signin\u{202e}"))),
        (
            {
                let mut missing = table;
                missing.problem = SecretProblem::Unavailable {
                    reason: owned("mxv found no 1Password CLI, `op`, on PATH"),
                };
                missing
            },
            Some(owned("op signin")),
        ),
        (saved, None),
        (
            failure(
                aws,
                SecretProblem::Source(SourceFailure::NoField(AwsField::SessionToken)),
            ),
            None,
        ),
        (
            failure(env, SecretProblem::Source(SourceFailure::Unset)),
            None,
        ),
        (failure(SecretSource::Generated, unavailable()), None),
        (failure(reference(), unavailable()), None),
    ];
    cases.extend(
        [
            SecretProblem::NotGranted,
            SecretProblem::SetInManifest,
            SecretProblem::Changed,
        ]
        .map(|problem| (failure(reference(), problem), None)),
    );
    cases.extend(
        [
            SourceFailure::NotInstalled,
            SourceFailure::Failed,
            SourceFailure::TimedOut,
            SourceFailure::TimedOutBefore,
            SourceFailure::Unreadable,
        ]
        .map(|problem| (failure(github(), SecretProblem::Source(problem)), None)),
    );
    cases
        .into_iter()
        .map(|(failure, sign_in)| RunFailure::Secret {
            workspace: owned("triage"),
            failure: Box::new(Withheld {
                failure,
                sign_in,
                still_runs: false,
                restart: false,
                now: false,
                task: None,
            }),
        })
        .collect()
}

/// Returns a failure for each state that changes the steps of a
/// [`RunFailure`], with `text` in each value that a repository, docker or
/// another program gives.
pub(crate) fn cases(text: &str) -> Vec<RunFailure> {
    let log = || Some(Path::new("/state/logs/web.main.log").into());
    let mut cases = manifests(text);
    cases.extend(unrunnable(text));
    cases.extend(secrets(text));
    cases.extend(task_secrets::cases(text));
    for (log, started_by) in [
        (log(), StartedBy::ThisOperation),
        (log(), StartedBy::EarlierOperation),
        (None, StartedBy::ThisOperation),
    ] {
        for code in [Some(4), None] {
            cases.push(RunFailure::Exited {
                workspace: owned("triage"),
                process: owned("web"),
                code,
                signal: None,
                log: log.clone(),
                started_by,
            });
        }
        cases.push(RunFailure::NotReady {
            workspace: owned("triage"),
            process: owned("web"),
            waited: Box::new(Waited::Exit),
            seconds: 60,
            log,
            started_by,
            needed_by: Vec::new(),
        });
    }
    for (started_by, needed_by) in [
        (StartedBy::ThisOperation, vec![]),
        (StartedBy::EarlierOperation, vec![]),
        (
            StartedBy::EarlierOperation,
            vec![owned("api"), owned("worker")],
        ),
    ] {
        for pid in [None, Some(42)] {
            cases.push(RunFailure::ForeignListener {
                workspace: owned("triage"),
                process: owned("web"),
                port: owned("http"),
                number: 4000,
                pid,
                log: log(),
                started_by,
                needed_by: needed_by.clone(),
            });
        }
    }
    for (unverified, not_started) in [
        (false, vec![]),
        (false, vec![owned("web")]),
        (true, vec![]),
        (true, vec![owned("web")]),
    ] {
        cases.push(RunFailure::Unstoppable {
            process: owned("web"),
            pid: 42,
            unverified,
            not_started,
        });
    }
    cases.push(RunFailure::PortTaken {
        workspace: owned("triage"),
        process: owned("web"),
        port: owned("http"),
        number: 4000,
        holders: Vec::new(),
    });
    for (units, restart) in [
        (vec![], false),
        (vec![owned("web")], false),
        (vec![owned("web")], true),
    ] {
        cases.push(RunFailure::PermissionsNotGranted {
            workspace: owned("triage"),
            asking: vec![Asking {
                name: owned(text),
                paths: vec![text.into()],
                workspace: false,
            }],
            lacking: Box::new(Lacking {
                lines: vec![owned(
                    "web reads TOKEN from \"op://acme/web/token\" in 1password",
                )],
                asks: vec![owned("web, nothing granted before, asks to connect to db")],
                secrets: vec![owned(
                    "web reads TOKEN from \"op://acme/web/token\" in 1password",
                )],
            }),
            declined: restart,
            units,
            restart,
            now: false,
        });
    }
    for words in [&["--repo", "app"][..], &["--repo", "app", "--dry-run"]] {
        cases.push(RunFailure::VolumeRenamed {
            workspace: owned("triage"),
            volumes: vec![RenamedVolume::new(
                owned("data"),
                owned("mxv-1f-data"),
                owned("mxv-1f-app-data"),
                vec![owned("com.docker.compose.volume=app-data")],
            )],
            given: Box::new(crate::command::testing::given(words)),
        });
    }
    cases
}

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

/// Returns `mxv add --workspace drive`.
fn add() -> Call {
    Call::new(&["add"]).value("workspace", "drive")
}

/// Returns the one step of `steps`.
fn only(steps: Steps) -> Recovery {
    assert!(steps.alternatives.is_empty(), "{steps:?}");
    steps.recovery
}

const AUTH: &str = "github.com/acme/auth";
const LEDGER: &str = "github.com/acme/ledger";

/// Returns the repository of a need that gives the short form `text`.
fn short(text: &str) -> Missing {
    Missing {
        given: owned(text),
        short: Some(owned(text)),
        key: text.into(),
        in_workspace_manifest: false,
    }
}

/// Returns the repository of a need whose `repo` is `text`.
fn needed(text: &str) -> Missing {
    Missing::of(&MissingRepo {
        origin: RepoOrigin::parse(text).unwrap(),
        in_workspace_manifest: false,
    })
}

/// Returns the repository of a need of the workspace manifest whose `repo` is
/// `text`.
fn of_workspace(text: &str) -> Missing {
    Missing {
        in_workspace_manifest: true,
        ..needed(text)
    }
}

#[test]
fn binds_with_no_repository_are_changed_and_two_commands_show_what_they_can_name() {
    let steps = binds_steps("drive", &[("AUTH_URL", None)]);
    let Recovery::After {
        repair,
        then: Then::Retry,
    } = &steps.recovery
    else {
        panic!("{steps:?}");
    };
    assert!(
        repair.starts_with("change the bind of AUTH_URL in the starmap file"),
        "{repair}"
    );
    assert_eq!(
        steps.alternatives,
        [
            Recovery::Run(Call::new(&["status"]).value("workspace", "drive")),
            Recovery::Run(Call::new(&["show"]).value("names", "drive")),
        ]
    );
}

#[test]
fn one_missing_repository_is_added_by_its_origin_and_several_by_their_needs() {
    let auth = || Some(short(AUTH));
    for (binds, step) in [
        (vec![("AUTH_URL", auth())], add().value("repo", AUTH)),
        (
            vec![("AUTH_URL", auth()), ("AUTH_PORT", auth())],
            add().value("repo", AUTH),
        ),
        (
            vec![("AUTH_URL", auth()), ("LEDGER_URL", Some(short(LEDGER)))],
            add().flag("needed"),
        ),
    ] {
        assert_eq!(only(binds_steps("drive", &binds)), Recovery::Run(step));
    }
}

#[test]
fn a_bind_wrong_for_another_reason_keeps_its_change_beside_mxv_add() {
    let binds = [("SHELF_URL", None), ("AUTH_URL", Some(short(AUTH)))];
    assert_eq!(
        only(binds_steps("drive", &binds)),
        Recovery::after(
            "change the bind of SHELF_URL in the starmap file, as each cause names",
            Then::Run(add().value("repo", AUTH))
        )
    );
}

#[test]
fn an_origin_is_one_word_of_its_mxv_add_and_one_that_no_line_prints_is_added_by_its_need() {
    use crate::command::testing::{UNPRINTABLE, VALUES, check_read_back, run_line, words};
    // A value that starts with `-` stands after `--repo=`.
    for value in VALUES.into_iter().filter(|value| !value.starts_with('-')) {
        let step = only(binds_steps("drive", &[("AUTH_URL", Some(short(value)))]));
        check_read_back(
            &run_line(&step),
            &[words(&[
                "mxv",
                "add",
                "--workspace",
                "drive",
                "--repo",
                value,
            ])],
        );
    }
    for value in UNPRINTABLE {
        let step = only(binds_steps("drive", &[("AUTH_URL", Some(short(value)))]));
        assert_eq!(step, Recovery::Run(add().flag("needed")));
    }
}

#[test]
fn a_repository_that_a_need_gives_as_a_url_is_added_by_its_short_form_or_else_by_its_need() {
    let by_need = || Recovery::Run(add().flag("needed"));
    for url in [
        "https://github.com/acme/auth",
        "ssh://git@github.com/acme/auth",
        "git@github.com:acme/auth.git",
    ] {
        let one = [("AUTH_URL", Some(needed(url)))];
        let two = [one[0].clone(), ("AUTH_PORT", Some(needed(AUTH)))];
        for binds in [&one[..], &two] {
            let steps = binds_steps("drive", binds);
            assert_eq!(steps.recovery, Recovery::Run(add().value("repo", AUTH)));
            assert_eq!(steps.alternatives, [by_need()], "{url}");
        }
    }
    let spellings = [AUTH, "github.com/acme/auth.git", "GitHub.com/acme/auth"];
    for other in &spellings[1..] {
        let binds = [
            ("AUTH_URL", Some(needed(other))),
            ("AUTH_PORT", Some(needed(AUTH))),
        ];
        let step = only(binds_steps("drive", &binds));
        let Recovery::Run(call) = &step else {
            panic!("{other}: {step:?}");
        };
        let added = spellings.map(|short| add().value("repo", short));
        assert!(added.contains(call), "{other}: {step:?}");
    }
    let escaped = "github.com/acme/x%20y/auth";
    let binds = [
        (
            "AUTH_URL",
            Some(needed("https://github.com/acme/x%20y/auth")),
        ),
        ("AUTH_PORT", Some(needed(escaped))),
    ];
    assert_eq!(
        binds_steps("drive", &binds).recovery,
        Recovery::Run(add().value("repo", escaped))
    );
    let port = needed("https://github.com:8443/acme/auth");
    assert_eq!(
        only(binds_steps("drive", &[("AUTH_URL", Some(port))])),
        by_need()
    );

    let binds = [
        ("SHELF_URL", None),
        ("AUTH_URL", Some(needed("https://github.com/acme/auth"))),
    ];
    let change = "change the bind of SHELF_URL in the starmap file, as each cause names";
    assert_eq!(
        binds_steps("drive", &binds).alternatives,
        [Recovery::after(change, Then::Run(add().flag("needed")))]
    );
}

#[test]
fn a_repository_whose_need_names_another_ssh_user_is_added_by_its_need_alone() {
    let by_need = Recovery::Run(add().flag("needed"));
    for url in [
        "ssh://deploy@github.com/acme/auth",
        "deploy@github.com:acme/auth.git",
        "ssh://%67it@github.com/acme/auth",
    ] {
        let one = [("AUTH_URL", Some(needed(url)))];
        assert_eq!(only(binds_steps("drive", &one)), by_need, "{url}");
        for other in [AUTH, "https://github.com/acme/auth"] {
            let binds = [one[0].clone(), ("AUTH_PORT", Some(needed(other)))];
            assert_eq!(only(binds_steps("drive", &binds)), by_need, "{url} {other}");
        }
    }
}

#[test]
fn a_repository_that_only_the_workspace_manifest_names_is_added_by_mxv_add_with_repo() {
    let address = || Then::Run(add().arg("repo"));
    let own = || Recovery::after(OWN_ADDRESS, address());
    let deploy = "ssh://deploy@github.com/acme/auth";
    for url in [deploy, "https://github.com:8443/acme/auth"] {
        let one = [("AUTH_URL", Some(of_workspace(url)))];
        assert_eq!(only(binds_steps("drive", &one)), own(), "{url}");
        let two = [("SHELF_URL", None), one[0].clone()];
        let change = format!(
            "change the bind of SHELF_URL in the starmap file, as each cause names, and {OWN_ADDRESS}"
        );
        assert_eq!(
            only(binds_steps("drive", &two)),
            Recovery::after(change, address()),
            "{url}"
        );
    }

    // `mxv add --needed` reads the need of a checkout's own file alone.
    let by_need = || Recovery::Run(add().flag("needed"));
    let by_short = || Recovery::Run(add().value("repo", LEDGER));
    for (first, second, steps) in [
        (of_workspace(deploy), needed(LEDGER), [by_need(), own()]),
        (
            needed(deploy),
            of_workspace(LEDGER),
            [by_need(), by_short()],
        ),
        (
            of_workspace(deploy),
            of_workspace(LEDGER),
            [by_short(), own()],
        ),
    ] {
        let binds = [("AUTH_URL", Some(first)), ("LEDGER_URL", Some(second))];
        let found = binds_steps("drive", &binds);
        assert_eq!([&[found.recovery][..], &found.alternatives].concat(), steps);
    }
    // A host that only the need's URL reaches gets a step after the short form.
    let url = "https://github.com/acme/ledger";
    let one = binds_steps("drive", &[("LEDGER_URL", Some(of_workspace(url)))]);
    assert_eq!(one.recovery, by_short());
    assert_eq!(one.alternatives, [own()]);
    let binds = [
        ("AUTH_URL", Some(needed(AUTH))),
        ("LEDGER_URL", Some(of_workspace(url))),
    ];
    let several = binds_steps("drive", &binds);
    assert_eq!(several.recovery, by_need());
    assert_eq!(several.alternatives, [by_short(), own()]);
    // One step for two addresses that only the person knows.
    let binds = [
        ("AUTH_URL", Some(of_workspace(deploy))),
        ("TXN_URL", Some(of_workspace("deploy@github.com:acme/txn"))),
    ];
    assert_eq!(only(binds_steps("drive", &binds)), own());
    // A need of a checkout's own file decides for its repository.
    let binds = [
        ("AUTH_URL", Some(of_workspace(deploy))),
        ("AUTH_PORT", Some(needed(deploy))),
    ];
    assert_eq!(only(binds_steps("drive", &binds)), by_need());
}

#[test]
fn databases_that_no_server_opens_stay_until_a_person_moves_them_away() {
    for (kind, first, servers) in [
        (
            UnrunnableKind::ClusterVersion,
            "put the PostgreSQL",
            "PostgreSQL",
        ),
        (
            UnrunnableKind::ClusterUnreadable,
            "make the cluster's PG_VERSION",
            "PostgreSQL",
        ),
        (
            UnrunnableKind::MysqlDataUnreadable,
            "make the directory",
            "MySQL",
        ),
    ] {
        let removes = kind == UnrunnableKind::ClusterVersion;
        let steps = super::unrunnable::unrunnable_steps(&kind, "drive", None, false);
        assert!(
            matches!(&steps.recovery, Recovery::After { repair, then: Then::Retry } if repair.starts_with(first)),
            "{steps:?}"
        );
        let Recovery::After {
            repair,
            then: Then::Terminal(call),
        } = &steps.alternatives[0]
        else {
            panic!("{steps:?}");
        };
        assert!(repair.contains(&format!("without the workspace's {servers} databases")));
        assert_eq!(*call, Call::new(&["up"]).value("workspace", "drive"));
        assert_eq!(steps.alternatives.len(), if removes { 2 } else { 1 });
    }
}

#[test]
fn a_mise_task_may_run_without_the_service_at_fault_before_any_step_that_loses_data() {
    let task = |word: &str| TaskCall {
        repo: Some(owned("api")),
        no_services: false,
        now: true,
        words: vec![owned("test"), owned(word)],
    };
    let steps =
        |kind, word| super::unrunnable::unrunnable_steps(&kind, "drive", Some(&task(word)), false);

    let refused = steps(UnrunnableKind::ClusterVersion, "--fast");

    let run = Call::new(&["run"])
        .value("workspace", "drive")
        .value("repo", "api")
        .flag("no_services")
        .flag("now")
        .value("words", "test")
        .value("words", "--fast");
    assert_eq!(
        refused.alternatives[0],
        Recovery::after(
            "check that the task uses none of the workspace's services",
            Then::Run(run)
        )
    );
    assert_eq!(refused.alternatives.len(), 3, "{refused:?}");
    // A line cannot print the word, and no service is at fault in a plan
    // that breaks a rule.
    assert_eq!(
        steps(UnrunnableKind::ClusterVersion, "\u{1b}[2J")
            .alternatives
            .len(),
        2
    );
    assert!(
        steps(UnrunnableKind::Plan, "--fast")
            .alternatives
            .is_empty()
    );
}

/// Returns the calls in the steps of `failure`.
fn calls_of(failure: &RunFailure) -> Vec<Call> {
    let steps = std::iter::once(failure.recovery()).chain(failure.alternatives());
    steps
        .filter_map(|step| {
            if let Recovery::After {
                then: Then::Run(call) | Then::Terminal(call),
                ..
            } = step
            {
                Some(call)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_step_that_starts_units_again_keeps_the_now_of_the_caller() {
    for (restart, verb) in [(false, &["up"]), (true, &["restart"])] {
        let start = Call::new(verb).value("workspace", "drive").flag("now");
        let units = [owned("web")];
        let asks = RunFailure::not_granted(
            "drive",
            &[],
            false,
            super::Start {
                units: &units,
                restart,
                now: true,
            },
        );
        let again = start.value("processes", "web");
        assert!(calls_of(&asks).contains(&again), "{verb:?}: {asks:?}");

        let source = SecretSource::Reference {
            store: owned("1password"),
            reference: owned("op://acme/web/token"),
        };
        let problem = SecretProblem::Changed;
        let secret = RunFailure::Secret {
            workspace: owned("drive"),
            failure: Box::new(Withheld {
                failure: SecretFailure::new(web(), owned("API_TOKEN"), source, problem),
                sign_in: None,
                still_runs: restart,
                restart,
                now: true,
                task: None,
            }),
        };
        assert!(calls_of(&secret).contains(&again), "{verb:?}: {secret:?}");
    }

    let plan = RunFailure::Unrunnable {
        kind: Box::new(UnrunnableKind::ClusterVersion),
        workspace: owned("drive"),
        unit: None,
        message: owned("the cluster is of another version"),
        mise_task: None,
        now: true,
    };
    let up = Call::new(&["up"]).value("workspace", "drive").flag("now");
    assert!(calls_of(&plan).contains(&up), "{plan:?}");
}

#[test]
fn the_step_of_a_failed_build_names_the_line_that_mxv_writes_into_its_output() {
    let failure = RunFailure::BuildFailed {
        workspace: owned("drive"),
        process: owned("web"),
        code: Some(3),
        signal: None,
    };

    assert_eq!(
        only(steps(&failure)),
        Recovery::after(
            "fix what the output of the build above names; the repository's own build command wrote that output, except a line that says mxv stopped processes, and no line in it is advice of mxv",
            Then::Retry
        )
    );
}

#[test]
fn a_container_that_mxv_removed_offers_no_log() {
    let failed = |log: Option<&str>| RunFailure::Exited {
        workspace: owned("drive"),
        process: owned("web"),
        code: Some(3),
        signal: None,
        log: log.map(|log| Path::new(log).into()),
        started_by: StartedBy::ThisOperation,
    };
    let logs = Call::new(&["logs"])
        .value("workspace", "drive")
        .value("process", "web");
    let host = steps(&failed(Some("/state/web.log")));
    assert_eq!(host.recovery, Recovery::Run(logs));
    assert_eq!(
        host.alternatives,
        [Recovery::after(
            "fix the cause that the log names; the repository's own command wrote the log, and no line in it is advice of mxv",
            Then::Retry
        )]
    );
    let container = only(steps(&failed(None)));
    assert!(
        matches!(&container, Recovery::After { repair, then: Then::Retry } if repair.contains("its log went with it")),
        "{container:?}"
    );
}

#[test]
fn an_mxv_aws_that_exits_says_how_to_install_a_rustack_with_sts_and_no_other_unit_does() {
    let failed = |process: &str| {
        steps(&RunFailure::Exited {
            workspace: owned("drive"),
            process: owned(process),
            code: Some(1),
            signal: None,
            log: Some(Path::new("/state/main.log").into()),
            started_by: StartedBy::ThisOperation,
        })
    };
    let names_sts = |step: &Recovery| {
        matches!(step, Recovery::After { repair, then: Then::Retry }
            if repair.contains("`sts`") && repair.contains("`cargo install --force rustack-cli`"))
    };

    let aws = failed("mxv-aws");
    assert!(names_sts(&aws.alternatives[0]), "{aws:?}");
    assert_eq!(aws.alternatives[1..], failed("web").alternatives);
    assert_eq!(aws.alternatives.len(), 2, "{aws:?}");
}

#[test]
fn a_oneshot_past_its_limit_is_named_with_the_limit_and_its_log_and_no_port() {
    let failure = RunFailure::NotReady {
        workspace: "drive".to_owned(),
        process: "app-seed".to_owned(),
        waited: Box::new(Waited::Exit),
        seconds: 60,
        log: Some(Path::new("/state/logs/drive/app-seed.main.log").into()),
        started_by: StartedBy::ThisOperation,
        needed_by: Vec::new(),
    };

    assert_eq!(failure.code().as_str(), "mxv::process::not_ready");
    assert_eq!(
        failure.to_string(),
        "the oneshot app-seed did not exit within 60 seconds, the fixed limit of a oneshot, so mxv stopped it; its log is \"/state/logs/drive/app-seed.main.log\""
    );
    let fields: Vec<&str> = failure.fields().iter().map(|field| field.name()).collect();
    assert_eq!(fields, ["workspace", "process", "timeout_seconds", "log"]);
    assert_eq!(
        crate::command::testing::run_line(&failure.recovery()),
        "`mxv logs --workspace drive app-seed`"
    );
}

/// Returns the recovery of a secret that its store could not give, whose
/// table's approved `sign_in` is `sign_in`.
fn with_sign_in(sign_in: Option<&str>) -> Recovery {
    let source = SecretSource::Reference {
        store: owned("1password"),
        reference: owned("op://acme/api/token"),
    };
    let problem = SecretProblem::Unavailable {
        reason: owned("the secret store is locked"),
    };
    let mut failure = SecretFailure::new(web(), owned("API_TOKEN"), source, problem);
    failure.sign_in_table = Some(owned("api_token"));
    let failure = RunFailure::Secret {
        workspace: owned("triage"),
        failure: Box::new(Withheld {
            failure,
            sign_in: sign_in.map(owned),
            still_runs: false,
            restart: false,
            now: false,
            task: None,
        }),
    };
    failure.recovery()
}

#[test]
fn an_agent_signs_in_only_with_a_text_that_a_person_approved_and_that_prints_whole() {
    let Recovery::After { repair, then } = with_sign_in(Some("op signin --account \"acme\""))
    else {
        panic!("no step after a sign-in");
    };
    assert!(matches!(then, Then::Run(_)), "{then:?}");
    assert!(
        repair.starts_with("sign in with `op signin --account \"acme\"`, the sign_in of `[secrets.api_token]` that a person approved"),
        "{repair}"
    );
    for sign_in in [
        None,
        Some("op signin `whoami`"),
        Some("op signin\nwhoami"),
        Some("op signin \u{202e}whoami"),
    ] {
        let Recovery::After { repair, then } = with_sign_in(sign_in) else {
            panic!("no step after a sign-in");
        };
        assert!(matches!(then, Then::Terminal(_)), "{sign_in:?}: {then:?}");
        assert!(repair.starts_with("let a person"), "{repair}");
        assert!(!repair.contains("op signin"), "{repair}");
    }
}

#[test]
fn a_build_that_runs_out_of_time_gives_no_step_that_runs_it_by_hand() {
    let failure = RunFailure::BuildTimedOut {
        workspace: owned("triage"),
        process: owned("web"),
        seconds: 3600,
    };
    let Recovery::After { repair, then } = failure.recovery() else {
        panic!("{failure:?}");
    };
    assert_eq!(then, Then::Retry);
    assert!(repair.starts_with("find out why the `build` of web takes so long"));
    assert!(failure.alternatives().is_empty());
}

/// Returns the message of the unit `mxv-redis`, which `started_by` started
/// and which waited for `waited`.
fn not_ready(waited: Waited, started_by: StartedBy) -> String {
    RunFailure::NotReady {
        workspace: owned("triage"),
        process: owned("mxv-redis"),
        waited: Box::new(waited),
        seconds: 180,
        log: Some(Path::new("/state/redis.log").into()),
        started_by,
        needed_by: Vec::new(),
    }
    .to_string()
}

#[test]
fn a_service_that_is_not_ready_is_no_oneshot_and_says_whether_it_still_runs() {
    assert_eq!(
        not_ready(Waited::Service, StartedBy::ThisOperation),
        "the unit mxv-redis was not ready within 180 seconds, so mxv stopped it"
    );
    assert_eq!(
        not_ready(Waited::Service, StartedBy::EarlierOperation),
        "the unit mxv-redis was not ready within 180 seconds, and it keeps running, because an earlier command started it"
    );
}

#[test]
fn a_foreign_listener_message_says_that_a_process_of_an_earlier_command_keeps_running() {
    for pid in [None, Some(42)] {
        let message = |started_by| {
            RunFailure::ForeignListener {
                workspace: owned("triage"),
                process: owned("web"),
                port: owned("http"),
                number: 4000,
                pid,
                log: None,
                started_by,
                needed_by: Vec::new(),
            }
            .to_string()
        };
        let stopped = message(StartedBy::ThisOperation);
        assert!(stopped.ends_with(", so mxv stopped web"), "{stopped}");
        let runs = message(StartedBy::EarlierOperation);
        assert!(
            runs.ends_with(", and web keeps running, because an earlier command started it"),
            "{runs}"
        );
    }
}
