use std::fs;
use std::path::Path;

use crate::manifest::ManifestProblem;
use crate::record::{Checkout, Workspace};
use crate::testing::{texts, unmade_clone, write};

/// Returns a workspace with the checkouts `folders`, each a directory.
fn several(dir: &Path, folders: &[&str]) -> Workspace {
    let path = dir.join("triage");
    let checkouts = folders
        .iter()
        .map(|folder| {
            fs::create_dir_all(path.join(folder)).unwrap();
            Checkout::new(
                (*folder).to_owned(),
                &dir.join("source").join(folder),
                path.join(folder),
                "triage".to_owned(),
                "refs/remotes/origin/main".to_owned(),
                unmade_clone(),
            )
        })
        .collect();
    Workspace::new("triage".parse().unwrap(), path, checkouts)
}

const AUTH: &str = "ports = [\"http\"]\n\n[processes.api]\nargv = [\"true\"]\nports = { PORT = \"http\" }\nlisten = \"http\"\n";

const INBOX: &str = "[processes.server]\nargv = [\"true\"]\ndepends_on = [\"auth/api\"]\npermissions = { connect = [\"auth/api\"] }\n\n[processes.seed]\nargv = [\"true\"]\noneshot = true\ndepends_on = [\"auth/api\"]\n\n[containers.cache]\nimage = \"redis:7.4\"\ndepends_on = [\"auth/api\"]\n";

#[test]
fn a_unit_of_another_checkout_takes_its_merged_name_in_depends_on_and_connect() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["auth", "inbox"]);
    write(workspace.path.join("auth/mxv.toml"), AUTH);
    write(workspace.path.join("inbox/mxv.toml"), INBOX);

    let manifest = workspace.manifest().unwrap().unwrap();

    let server = &manifest.processes["inbox-server"];
    assert_eq!(texts(&server.depends_on), ["auth-api"]);
    assert!(server.other_units.is_empty());
    assert_eq!(
        texts(&server.permissions.as_ref().unwrap().connect),
        ["auth-api"]
    );
    let seed = &manifest.processes["inbox-seed"];
    assert_eq!(texts(&seed.depends_on), ["auth-api"]);
    assert!(seed.oneshot);
    assert_eq!(
        texts(&manifest.containers["inbox-cache"].depends_on),
        ["auth-api"]
    );
    let order = manifest.units_in_order();
    let at = |name: &str| order.iter().position(|unit| unit.as_str() == name).unwrap();
    for dependent in ["inbox-cache", "inbox-seed", "inbox-server"] {
        assert!(at("auth-api") < at(dependent), "{order:?}");
    }
}

#[test]
fn a_folder_that_the_workspace_manifest_marks_deployed_adds_no_order_and_no_grant() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["inbox", "web"]);
    write(workspace.path.join("inbox/mxv.toml"), INBOX);
    write(
        workspace.manifest_file(),
        "[deployed.auth]\nurl = \"https://auth.example.org\"\n",
    );

    let manifest = workspace.manifest().unwrap().unwrap();

    let server = &manifest.processes["inbox-server"];
    assert!(server.depends_on.is_empty());
    assert!(server.other_units.is_empty());
    assert!(server.permissions.as_ref().unwrap().connect.is_empty());
    assert!(manifest.containers["inbox-cache"].depends_on.is_empty());
}

#[test]
fn a_folder_the_workspace_has_no_checkout_of_is_refused_with_its_file_and_line() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["inbox", "web"]);
    write(workspace.path.join("inbox/mxv.toml"), INBOX);

    let error = workspace.manifest().unwrap_err();

    // The first unit that names it, in name order, is the oneshot `seed`.

    assert_eq!(error.path, workspace.path.join("inbox/mxv.toml"));
    assert_eq!(error.line, Some(9));
    assert_eq!(
        error.problem,
        ManifestProblem::NoCheckout {
            unit: "seed".to_owned(),
            checkout: "auth".to_owned(),
            name: "api".to_owned(),
        }
    );
    assert_eq!(
        error.to_string(),
        format!(
            "\"{}\":9: `seed` depends on `auth/api`, and the workspace has no checkout `auth` and marks it deployed in no `[deployed.*]` table",
            workspace.path.join("inbox/mxv.toml").display()
        )
    );
}

#[test]
fn a_workspace_of_one_checkout_refuses_a_unit_of_another_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["inbox"]);
    write(workspace.path.join("inbox/mxv.toml"), INBOX);

    let error = workspace.manifest().unwrap_err();

    assert_eq!(error.path, workspace.path.join("inbox/mxv.toml"));
    assert!(
        matches!(&error.problem, ManifestProblem::NoCheckout { checkout, .. } if checkout == "auth"),
        "{error:?}"
    );
}

#[test]
fn a_unit_that_the_other_checkout_does_not_declare_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["auth", "inbox"]);
    write(workspace.path.join("auth/mxv.toml"), AUTH);
    write(
        workspace.path.join("inbox/mxv.toml"),
        "[processes.server]\nargv = [\"true\"]\ndepends_on = [\"auth/worker\"]\n",
    );

    let error = workspace.manifest().unwrap_err();

    assert_eq!(error.line, Some(3));
    assert_eq!(
        error.problem,
        ManifestProblem::Invalid {
            message: "`server` depends on `auth/worker`, and the checkout `auth` declares no unit `worker`".to_owned()
        }
    );
}

#[test]
fn a_dependency_cycle_across_checkouts_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["auth", "inbox"]);
    write(
        workspace.path.join("auth/mxv.toml"),
        "[processes.api]\nargv = [\"true\"]\ndepends_on = [\"inbox/server\"]\n",
    );
    write(
        workspace.path.join("inbox/mxv.toml"),
        "[processes.server]\nargv = [\"true\"]\ndepends_on = [\"auth/api\"]\n",
    );

    let error = workspace.manifest().unwrap_err();

    let ManifestProblem::Invalid { message } = &error.problem else {
        panic!("{error:?}");
    };
    assert!(
        message
            .ends_with("depends on itself through a dependency cycle of the workspace's checkouts"),
        "{message}"
    );
}

#[test]
fn the_workspace_manifest_may_name_a_unit_of_a_checkout_as_checkout_and_unit() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["auth", "inbox"]);
    write(workspace.path.join("auth/mxv.toml"), AUTH);
    write(
        workspace.manifest_file(),
        "[processes.probe]\nargv = [\"true\"]\ndepends_on = [\"auth/api\"]\n",
    );

    let manifest = workspace.manifest().unwrap().unwrap();

    assert_eq!(texts(&manifest.processes["probe"].depends_on), ["auth-api"]);
}

/// Returns the message of the refusal of the merged manifest of
/// `workspace`, which must be [`ManifestProblem::Invalid`].
fn invalid(workspace: &Workspace) -> String {
    let error = workspace.manifest().unwrap_err();
    let ManifestProblem::Invalid { message } = error.problem else {
        panic!("{error:?}");
    };
    message
}

const WEB: &str = "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"a/b-c\"]\npermissions = { connect = [\"a/b-c\"] }\n";

#[test]
fn a_unit_whose_merged_name_another_checkout_declares_is_refused() {
    // `a/b-c` and `a-b/c` both have the merged name `a-b-c`; only the
    // checkout `a-b` declares it.
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["a", "a-b", "x"]);
    write(
        workspace.path.join("a/mxv.toml"),
        "[processes.api]\nargv = [\"true\"]\n",
    );
    write(
        workspace.path.join("a-b/mxv.toml"),
        "[processes.c]\nargv = [\"true\"]\n",
    );
    write(workspace.path.join("x/mxv.toml"), WEB);

    assert_eq!(
        invalid(&workspace),
        "`web` depends on `a/b-c`, and the checkout `a` declares no unit `b-c`"
    );
}

#[test]
fn a_folder_whose_prefix_another_checkout_shares_is_refused() {
    // The folders `a.b` and `a-b` share the prefix `a-b`; only `a-b`
    // declares `api`.
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["a.b", "a-b", "x"]);
    write(
        workspace.path.join("a-b/mxv.toml"),
        "[processes.api]\nargv = [\"true\"]\n",
    );
    write(
        workspace.path.join("x/mxv.toml"),
        "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"a.b/api\"]\npermissions = { connect = [\"a.b/api\"] }\n",
    );

    assert_eq!(
        invalid(&workspace),
        "`web` depends on `a.b/api`, and the checkout `a.b` declares no unit `api`"
    );
}

#[test]
fn a_folder_that_differs_only_in_case_is_refused_on_a_case_sensitive_file_system() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("probe/auth")).unwrap();
    if dir.path().join("probe/AUTH").exists() {
        // The file system ignores case, so the two folders are one.
        return;
    }
    let workspace = several(dir.path(), &["Auth", "auth", "x"]);
    write(workspace.path.join("auth/mxv.toml"), AUTH);
    write(
        workspace.path.join("x/mxv.toml"),
        "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"Auth/api\"]\n",
    );

    // A folder with a capital is not a plain name, so the message does not
    // quote it.
    assert_eq!(
        invalid(&workspace),
        "`web` depends on (not quoted), and the checkout (not quoted) declares no unit `api`"
    );
}
