//! The merged names of units, ports and volumes that phase cannot run, and
//! the commands that read a workspace which holds one.

use super::several;
use crate::lookup::{checkout_prefix, prefixed};
use crate::manifest::{ManifestError, ManifestProblem};
use crate::record::Workspace;
use crate::testing::write;
use crate::workspaces::folder_name;

/// The folder of the checkout whose merged names are long.
fn long_folder() -> String {
    "a".repeat(40)
}

/// Returns a workspace of the checkout [`long_folder`], whose file is
/// `long`, and `web`, whose file is `web`.
fn workspace(dir: &std::path::Path, long: &str, web: &str) -> Workspace {
    let folder = long_folder();
    let workspace = several(dir, &["web", folder.as_str()]);
    write(workspace.path.join(&folder).join("mxv.toml"), long);
    write(workspace.path.join("web/mxv.toml"), web);
    workspace
}

/// Returns a file whose unit, port and volume are as given.
fn declaring(unit: &str, port: &str, volume: &str) -> String {
    format!(
        "ports = [\"{port}\"]\n[containers.{unit}]\nimage = \"redis:7\"\nvolumes = {{ {volume} = \"/data\" }}\n"
    )
}

const WEB: &str = "[processes.web]\nargv = [\"true\"]\n";

fn assert_too_long(error: &ManifestError, workspace: &Workspace, name: &str) {
    assert_eq!(
        error.path,
        workspace.path.join(long_folder()).join("mxv.toml")
    );
    assert_eq!(error.line, None);
    assert_eq!(
        error.problem,
        ManifestProblem::Invalid {
            message: format!(
                "the merged name `{name}` is longer than 64 bytes, so give its checkout a shorter folder name with `--as`"
            )
        }
    );
}

#[test]
fn a_merged_name_of_64_bytes_is_read_and_one_of_65_is_refused_for_a_unit_a_port_and_a_volume() {
    let (fits, long) = ("b".repeat(23), "b".repeat(24));
    let dir = tempfile::tempdir().unwrap();
    let read = workspace(dir.path(), &declaring(&fits, &fits, &fits), WEB);
    let manifest = read.manifest().unwrap().unwrap();
    assert!(
        manifest
            .containers
            .contains_key(format!("{}-{fits}", long_folder()).as_str())
    );
    for text in [
        declaring(&long, "p", "v"),
        declaring("u", &long, "v"),
        declaring("u", "p", &long),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let refused = workspace(dir.path(), &text, WEB);
        let error = refused.manifest().unwrap_err();
        assert_too_long(&error, &refused, &format!("{}-{long}", long_folder()));
    }
}

#[test]
fn the_workspace_manifest_alone_is_read_beside_a_merged_name_that_is_too_long() {
    let long = "b".repeat(24);
    let merged = format!("{}-{long}", long_folder());
    for shared in [
        "[secrets.npm]\ncheck = [\"npm\", \"whoami\"]\nsign_in = \"npm login\"\n".to_owned(),
        format!("[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"{merged}\"]\n"),
        format!(
            "[processes.proxy]\nargv = [\"true\"]\ncwd = \"web\"\ndepends_on = [\"{merged}\"]\npermissions = {{ connect = [\"{merged}\"] }}\n"
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let workspace = workspace(dir.path(), &declaring(&long, "p", "v"), WEB);
        write(workspace.manifest_file(), &shared);

        assert!(workspace.workspace_manifest().unwrap().is_some());
        assert!(workspace.secrets().is_ok());
        assert_eq!(workspace.task_homes().unwrap().len(), 3);
        assert_too_long(&workspace.manifest().unwrap_err(), &workspace, &merged);
    }
}

#[test]
fn a_unit_that_depends_on_another_checkouts_unit_with_a_long_merged_name_reports_that_name() {
    let long = "b".repeat(24);
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(
        dir.path(),
        &declaring(&long, "p", "v"),
        &format!("{WEB}depends_on = [\"{}/{long}\"]\n", long_folder()),
    );
    let error = workspace.manifest().unwrap_err();
    assert_too_long(&error, &workspace, &format!("{}-{long}", long_folder()));
}

#[test]
fn a_file_with_a_long_merged_name_and_an_unknown_checkout_reports_the_checkout_first() {
    let long = "b".repeat(24);
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(
        dir.path(),
        &format!(
            "[processes.{long}]\nargv = [\"true\"]\n[processes.c]\nargv = [\"true\"]\ndepends_on = [\"gone/api\"]\n"
        ),
        WEB,
    );
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.line, Some(5));
    assert_eq!(
        error.problem,
        ManifestProblem::NoCheckout {
            unit: "c".to_owned(),
            checkout: "gone".to_owned(),
            name: "api".to_owned(),
        }
    );
}

#[test]
fn an_invalid_workspace_manifest_is_reported_before_a_merged_name_that_is_too_long() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path(), &declaring(&"b".repeat(24), "p", "v"), WEB);
    write(workspace.manifest_file(), "routes = [\"gone\"]\n");
    assert_eq!(
        workspace.manifest().unwrap_err().path,
        workspace.manifest_file()
    );
}

#[test]
fn every_folder_and_unit_name_that_mxv_accepts_makes_a_merged_name_that_phase_runs() {
    let folders = ["a", "0", "web.app", "api_v2", "a-", "a_", "x.y-z_0"];
    let units = ["a", "0", "a-", "a_", "9-_x"];
    for folder in folders {
        assert!(folder_name(folder).is_ok(), "{folder}");
        for unit in units {
            let merged = prefixed(&checkout_prefix(folder), unit);
            assert!(merged.parse::<phase::AppName>().is_ok(), "{merged}");
        }
    }
}

#[test]
fn a_folder_that_no_name_may_start_with_is_refused_with_the_reason_that_the_start_gave() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["_web", "api"]);
    write(workspace.path.join("_web/mxv.toml"), WEB);

    let error = workspace.manifest().unwrap_err();

    assert_eq!(error.path, workspace.path.join("_web/mxv.toml"));
    let Err(reason) = crate::phase_plan::app_name("_web-web") else {
        panic!("phase runs `_web-web`");
    };
    assert_eq!(
        error.problem,
        ManifestProblem::Unrunnable {
            message: reason.message
        }
    );
    assert!(workspace.workspace_manifest().unwrap().is_none());
    assert_eq!(workspace.task_homes().unwrap().len(), 2);
}
