//! Tests of the volume-owner step that need no Docker daemon: the choice
//! of the owner, the helpers' arguments and labels, and the reading of
//! what `id` printed. The tests that run the helpers against a real
//! daemon are in the runner's tests.

use std::path::PathBuf;

use super::helper::{HELPER_IMAGE, chown_args, helper_of, id_args};
use super::{RunAs, Wanted, parse_id, wanted};
use crate::engine::container::names::{Identity, Scope, VolumeKey};
use crate::error::VolumeOwnerProblem;
use crate::name::AppName;
use crate::plan::{AppPlan, RunnerKind};
use crate::record::run::VolumeOwner;
use crate::source::{ImageReference, Source};

fn db(owner: Option<&str>, user: Option<&str>) -> AppPlan {
    let mut app = AppPlan::new(
        "db".parse().unwrap(),
        RunnerKind::Container,
        Source::image("postgres:17".parse().unwrap()),
    );
    app.container.owner = owner.map(str::to_owned);
    app.container.user = user.map(str::to_owned);
    app
}

fn owner(text: &str) -> Wanted {
    Wanted::Owner(text.parse::<VolumeOwner>().unwrap())
}

fn scope() -> Scope {
    let app: AppName = "db".parse().unwrap();
    Scope::app(
        Identity {
            labels: crate::engine::container::LabelPrefix::mxv(),
            id: "0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21".parse().unwrap(),
            run_record: PathBuf::from("/state/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json"),
        },
        &app,
    )
}

#[test]
fn the_volume_owner_is_the_plans_owner_then_the_run_as_user_then_the_images_user() {
    assert_eq!(
        wanted(&db(Some("999:999"), Some("1000:1000")), "70:70"),
        owner("999:999")
    );
    assert_eq!(
        wanted(&db(None, Some("1000:1000")), "70:70"),
        owner("1000:1000")
    );
    assert_eq!(wanted(&db(None, None), "70:70"), owner("70:70"));
    assert_eq!(wanted(&db(None, None), "70"), owner("70"));
}

#[test]
fn keep_and_a_run_as_user_or_image_user_of_root_leave_the_volumes_alone() {
    assert_eq!(
        wanted(&db(Some("keep"), Some("1000:1000")), "70"),
        Wanted::Skip
    );
    for user in ["", "0", "0:0", "00", "root", "root:root"] {
        assert_eq!(wanted(&db(None, Some(user)), "70"), Wanted::Skip, "{user}");
        assert_eq!(wanted(&db(None, None), user), Wanted::Skip, "{user}");
    }
}

#[test]
fn a_plans_owner_of_root_gives_the_volumes_to_root() {
    assert_eq!(
        wanted(&db(Some("0:0"), Some("1000:1000")), "70"),
        owner("0:0")
    );
    assert_eq!(wanted(&db(Some("0"), None), "70"), owner("0"));
}

#[test]
fn a_plans_owner_of_root_with_another_group_still_sets_the_group() {
    assert_eq!(wanted(&db(Some("0:70"), None), ""), owner("0:70"));
}

#[test]
fn a_user_that_is_a_name_is_resolved_in_the_image() {
    assert_eq!(
        wanted(&db(None, None), "postgres"),
        Wanted::Resolve(RunAs {
            user: "postgres".to_owned(),
            from_image: true,
        })
    );
    assert_eq!(
        wanted(&db(None, Some("1000:staff")), "postgres"),
        Wanted::Resolve(RunAs {
            user: "1000:staff".to_owned(),
            from_image: false,
        })
    );
}

#[test]
fn an_error_about_the_images_user_names_its_source_and_leaves_out_its_text() {
    let image_user = "ev\nil\u{1b}[31m";
    let Wanted::Resolve(run_as) = wanted(&db(None, None), image_user) else {
        panic!("the image's user should need resolving");
    };
    for problem in [
        VolumeOwnerProblem::ResolvesToRoot,
        VolumeOwnerProblem::IdFailed { status: 3 },
        VolumeOwnerProblem::IdUnreadable,
    ] {
        let message = run_as
            .clone()
            .error("db".parse().unwrap(), problem)
            .to_string();

        assert!(message.contains("the image's USER"), "{message}");
        assert!(!message.contains('\n'), "{message:?}");
        assert!(!message.contains('\u{1b}'), "{message:?}");
        assert!(!message.contains("[31m"), "{message:?}");
    }
}

#[test]
fn an_error_about_the_plans_run_as_user_quotes_it() {
    let Wanted::Resolve(run_as) = wanted(&db(None, Some("ev\nil")), "") else {
        panic!("the run-as user should need resolving");
    };

    let message = run_as
        .error("db".parse().unwrap(), VolumeOwnerProblem::ResolvesToRoot)
        .to_string();

    assert!(
        message.contains(r#"the user "ev\u{a}il" that"#),
        "{message}"
    );
    assert!(!message.contains('\n'), "{message:?}");
}

#[test]
fn the_helper_image_is_a_pinned_reference() {
    assert_eq!(
        HELPER_IMAGE.parse::<ImageReference>(),
        Ok(ImageReference::of_volume_helper())
    );
}

#[test]
fn the_chown_helper_is_pinned_by_digest_and_runs_with_only_the_chown_capability_and_its_volume() {
    assert!(
        HELPER_IMAGE.starts_with("busybox@sha256:"),
        "{HELPER_IMAGE}"
    );
    assert_eq!(HELPER_IMAGE.len(), "busybox@sha256:".len() + 64);
    let key = VolumeKey::new("data").unwrap();

    let args = chown_args(&scope(), &key, &"1000:1000".parse().unwrap());

    let joined = args.join(" ");
    for wanted in [
        "create --pull never",
        "--network none",
        "--cap-drop ALL --cap-add CHOWN",
        "--security-opt no-new-privileges",
        "--read-only",
        "--user 0:0",
        "--entrypoint chown",
        "--label mxv.role=volume-owner",
        "--label mxv.volume=data",
        "--label mxv.app=db",
        "--label mxv.workspace-id=0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21",
    ] {
        assert!(joined.contains(wanted), "{wanted} in {joined}");
    }
    assert!(!joined.contains("DAC_OVERRIDE"), "{joined}");
    assert!(!joined.contains("-R"), "{joined}");
    let mounts: Vec<&String> = args
        .iter()
        .zip(args.iter().skip(1))
        .filter(|(flag, _)| *flag == "--volume")
        .map(|(_, mount)| mount)
        .collect();
    let volume = scope().volume_name(&key);
    assert_eq!(mounts, [&format!("{volume}:/volume")]);
    assert_eq!(
        args.iter().rev().take(4).collect::<Vec<_>>(),
        ["/volume", "1000:1000", HELPER_IMAGE, "--"]
    );
}

#[test]
fn the_id_helper_runs_in_the_apps_image_as_its_user_with_no_capability_and_no_volume() {
    let args = id_args(&scope(), "postgres:17", "postgres", "-u");

    let joined = args.join(" ");
    for wanted in [
        "--network none",
        "--cap-drop ALL",
        "--security-opt no-new-privileges",
        "--read-only",
        "--user postgres",
        "--entrypoint id",
        "--label mxv.role=volume-owner",
    ] {
        assert!(joined.contains(wanted), "{wanted} in {joined}");
    }
    assert!(!joined.contains("--cap-add"), "{joined}");
    assert!(!joined.contains("--volume"), "{joined}");
    assert!(!joined.contains("mxv.volume"), "{joined}");
    assert_eq!(
        args.iter().rev().take(3).collect::<Vec<_>>(),
        ["-u", "postgres:17", "--"]
    );
}

#[test]
fn what_id_printed_counts_only_when_it_is_one_number_on_one_line() {
    assert_eq!(parse_id("1000\n"), Some(1000));
    assert_eq!(parse_id("0\n"), Some(0));
    assert_eq!(parse_id("1000"), Some(1000));
    for printed in [
        "",
        "\n",
        "password=made-up-1\n",
        "1000\n1000\n",
        " 1000\n",
        "+1000\n",
        "4294967296\n",
        "4294967295\n",
        "1000 password=made-up-1\n",
    ] {
        assert_eq!(parse_id(printed), None, "{printed:?}");
    }
}

/// The stable id of the tests' workspace.
const HELPER_WORKSPACE: &str = "0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21";

/// The path of the run record of the tests' state directory.
const HELPER_RUN_RECORD: &str = "/state/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json";

/// Returns the identity of the tests' workspace.
fn helper_identity() -> Identity {
    Identity {
        labels: crate::engine::container::LabelPrefix::mxv(),
        id: HELPER_WORKSPACE.parse().unwrap(),
        run_record: PathBuf::from(HELPER_RUN_RECORD),
    }
}

/// Returns the labels of a helper as `docker container inspect` prints
/// them, with the run-record label `run_record` when it is given.
fn helper_labels(workspace: &str, run_record: Option<&str>, role: &str, app: &str) -> String {
    let mut labels = serde_json::json!({
        "mxv.workspace-id": workspace,
        "mxv.role": role,
        "mxv.app": app,
    });
    if let Some(run_record) = run_record {
        labels["mxv.run-record"] = run_record.into();
    }
    labels.to_string()
}

#[test]
fn a_leftover_helper_is_one_whose_labels_name_the_workspace_the_role_and_the_app() {
    let identity = helper_identity();
    let app: AppName = "db".parse().unwrap();
    let of = |labels: &str| helper_of(&identity, Some(&app), labels);
    let own = r#"{"mxv.workspace-id":"0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21","mxv.run-record":"/state/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json","mxv.role":"volume-owner","mxv.app":"db","mxv.volume":"data"}"#;
    assert!(of(own));
    let id_helper = helper_labels(
        HELPER_WORKSPACE,
        Some(HELPER_RUN_RECORD),
        "volume-owner",
        "db",
    );
    assert!(of(&id_helper));
    for foreign in [
        helper_labels(
            "0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e22",
            Some(HELPER_RUN_RECORD),
            "volume-owner",
            "db",
        ),
        helper_labels(HELPER_WORKSPACE, Some(HELPER_RUN_RECORD), "volume-owner ", "db"),
        helper_labels(HELPER_WORKSPACE, Some(HELPER_RUN_RECORD), "volume-owner", "web"),
        r#"{"mxv.workspace-id":"0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21","mxv.run-record":"/state/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json","mxv.app":"db","mxv.container":"server"}"#.to_owned(),
        "null".to_owned(),
        "not json".to_owned(),
    ] {
        assert!(!of(&foreign), "{foreign}");
    }
    let web = helper_labels(
        HELPER_WORKSPACE,
        Some(HELPER_RUN_RECORD),
        "volume-owner",
        "web",
    );
    assert!(helper_of(&identity, None, &web));
}

#[test]
fn a_helper_whose_run_record_label_is_missing_or_names_another_state_directory_is_not_this_workspaces()
 {
    let identity = helper_identity();
    let app: AppName = "db".parse().unwrap();
    for run_record in [
        None,
        Some(""),
        Some("/elsewhere/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json"),
        Some("/state/runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json "),
        Some("/state/runs/../runs/0b9f3c8e6a1d4f7b9c2e5d8a7b6c4e21.json"),
    ] {
        let labels = helper_labels(HELPER_WORKSPACE, run_record, "volume-owner", "db");
        assert!(!helper_of(&identity, Some(&app), &labels), "{labels}");
        assert!(!helper_of(&identity, None, &labels), "{labels}");
    }
}
