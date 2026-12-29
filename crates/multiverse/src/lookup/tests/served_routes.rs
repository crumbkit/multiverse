use super::{several, workspace};
use crate::testing::write;

/// A manifest whose route `ghost` no unit of its own serves.
const GHOST: &str =
    "ports = [\"ghost\"]\nroutes = [\"ghost\"]\n[processes.idle]\nargv = [\"true\"]\n";

#[test]
fn a_route_that_no_unit_can_serve_warns_when_a_command_reads_the_workspaces_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), GHOST);
    let warnings = workspace.manifest().unwrap().unwrap().warnings;
    let [warning] = &warnings[..] else {
        panic!("{warnings:?}");
    };
    assert!(
        warning.starts_with("the route `ghost` leads to no unit, because "),
        "{warning}"
    );
}

#[test]
fn a_route_of_a_checkout_that_the_workspace_manifest_serves_gets_no_warning() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["web", "api"]);
    write(workspace.path.join("web/mxv.toml"), GHOST);
    let told = workspace.manifest().unwrap().unwrap().warnings;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("the route `web-ghost` "), "{told:?}");

    write(
        workspace.manifest_file(),
        "[processes.proxy]\nargv = [\"caddy\"]\nenv = { LISTEN = \":{port.web-ghost}\" }\n",
    );
    let told = workspace.manifest().unwrap().unwrap().warnings;
    assert_eq!(told, [""; 0]);
}
