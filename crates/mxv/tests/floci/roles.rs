//! The roles that an sts service declares, on Floci: `mxv-provision` creates
//! each one, and Floci gives a session, with a session tag, only for a role
//! that exists.

use std::path::Path;

use crate::aws_workspace::{Setup, assumes_declared_role, curl, host_directory, row};
use crate::{assume_named_role, post, text_of};

/// The role that [`assumes_declared_role`] declares.
const ROLE: &str = "orders-account";

/// An s3 service with one bucket and an sts service that declares no role.
const WITHOUT_ROLE: &str = "[service.files]\nkind = \"s3\"\nbuckets = [\"mxv-test-files\"]\n\n[service.identity]\nkind = \"sts\"\n";

/// Returns [`WITHOUT_ROLE`] with the role [`ROLE`].
fn with_role() -> String {
    format!("{WITHOUT_ROLE}roles.{ROLE} = {{}}\n")
}

/// Asserts that the server at `aws` gives a session of [`ROLE`] to a call
/// that passes a session tag.
#[track_caller]
fn assert_assumed(aws: &str) {
    let (status, body) = assume_named_role(aws, ROLE, "one");
    assert_eq!(status, "200", "{body}");
    assert!(!text_of(&body, "SessionToken").is_empty(), "{body}");
}

/// Asserts that the server at `aws` refuses a session of [`ROLE`].
#[track_caller]
fn assert_refused(aws: &str) {
    let (status, body) = assume_named_role(aws, ROLE, "one");
    assert_eq!(status, "403", "{body}");
    assert_eq!(text_of(&body, "Code"), "AccessDenied");
}

/// Returns the process ID of the app `name` of `setup`.
fn pid(setup: &Setup, name: &str) -> u64 {
    let (_, status) = setup.json(&["status", "-w", &setup.name, "--long"]);
    row(&status, name)["pid"]
        .as_u64()
        .unwrap_or_else(|| panic!("{name} does not run: {status}"))
}

/// Creates a workspace that runs `manifest` on the Floci in `floci`.
fn workspace(name: &str, manifest: &str, floci: &Path) -> Setup {
    let setup = Setup::new(name, manifest, Some(floci));
    setup.up();
    setup
}

#[test]
fn a_process_assumes_its_declared_role_with_a_session_tag_also_after_floci_was_killed() {
    let Some(floci) = host_directory("floci-aws", "a_process_assumes_its_declared_role") else {
        return;
    };
    let setup = workspace("mxvtest-floci-role", &assumes_declared_role(), &floci);
    let session = setup.checkout().join("sts.xml");
    let assumed = |text: &str| text.contains("assumed-role/orders-account/mxv-test");
    let first = std::fs::read_to_string(&session).unwrap();
    assert!(assumed(&first), "{first}");
    let log = setup.log("mxv-provision");
    assert!(log.contains("created the role orders-account"), "{log}");

    let killed = pid(&setup, "mxv-aws");
    let kill = std::process::Command::new("kill")
        .args(["-KILL", &killed.to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    setup.up();

    assert_ne!(pid(&setup, "mxv-aws"), killed);
    assert_assumed(&setup.aws());
    // The process assumes the role again when it starts again.
    std::fs::remove_file(&session).unwrap();
    let (exit, document) = setup.json(&["restart", "-w", &setup.name, "server"]);
    assert_eq!(exit, 0, "{document}");
    let second = std::fs::read_to_string(&session).unwrap();
    assert!(assumed(&second), "{second}");
}

#[test]
fn a_workspace_that_does_not_declare_the_role_of_another_is_refused_a_session() {
    let Some(floci) = host_directory("floci-aws", "a_workspace_that_does_not_declare") else {
        return;
    };
    let declares = workspace("mxvtest-floci-role-one", &with_role(), &floci);
    let other = workspace("mxvtest-floci-role-two", WITHOUT_ROLE, &floci);

    assert_assumed(&declares.aws());
    assert_refused(&other.aws());
}

#[test]
fn a_role_taken_out_of_the_manifest_works_until_down() {
    let Some(floci) = host_directory("floci-aws", "a_role_taken_out_of_the_manifest") else {
        return;
    };
    let setup = workspace("mxvtest-floci-role-removed", &with_role(), &floci);
    setup.write_manifest(WITHOUT_ROLE);

    setup.up();

    assert_assumed(&setup.aws());
    setup.down();
    setup.up();
    assert_refused(&setup.aws());
}

#[test]
fn a_role_added_to_a_running_workspace_is_created_and_keeps_floci_and_its_objects() {
    let Some(floci) = host_directory("floci-aws", "a_role_added_to_a_running_workspace") else {
        return;
    };
    let setup = workspace("mxvtest-floci-role-added", WITHOUT_ROLE, &floci);
    let object = format!("{}/mxv-test-files/kept.txt", setup.aws());
    let (status, body) = curl(&["-X", "PUT", "--data-binary", "kept", &object]);
    assert_eq!(status, "200", "{body}");
    let before = pid(&setup, "mxv-aws");
    assert_refused(&setup.aws());
    setup.write_manifest(&with_role());

    setup.up();

    assert_assumed(&setup.aws());
    assert_eq!(pid(&setup, "mxv-aws"), before);
    assert_eq!(curl(&[&object]), ("200".to_owned(), "kept".to_owned()));
}

#[test]
fn a_declared_role_that_exists_passes_and_one_that_floci_refuses_fails_the_provisioning() {
    let Some(floci) = host_directory("floci-aws", "a_declared_role_that_exists_passes") else {
        return;
    };
    let setup = workspace("mxvtest-floci-role-exists", WITHOUT_ROLE, &floci);
    let (status, body) = post(
        &setup.aws(),
        "iam",
        "application/x-www-form-urlencoded",
        &format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={ROLE}&AssumeRolePolicyDocument=%7B%22Version%22%3A%222012-10-17%22%2C%22Statement%22%3A%5B%5D%7D"
        ),
    );
    assert_eq!(status, "200", "{body}");
    setup.write_manifest(&with_role());

    setup.up();

    let log = setup.log("mxv-provision");
    assert!(
        log.contains("the role orders-account exists already"),
        "{log}"
    );

    // The manifest refuses a name of 65 characters before `up` starts
    // anything, so the test gives it to the provisioning itself.
    let name = "r".repeat(65);
    let spec = serde_json::json!({
        "dynamodb": null,
        "aws": setup.port("mxv-aws"),
        "roles": [name],
    });
    let output = setup
        .command(&["phase", "provision", &spec.to_string()])
        .output()
        .unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(
        error.starts_with(&format!(
            "mxv-provision: the backend refused to create the role {name} with HTTP status 400: \"ValidationError\": "
        )),
        "{error}"
    );
}
