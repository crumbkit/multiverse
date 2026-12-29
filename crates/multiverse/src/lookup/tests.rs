use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::lookup::ManifestSource;
use crate::manifest::ManifestProblem;
use crate::needs::Holder;
use crate::record::{Checkout, Workspace};
use crate::testing::{texts, unmade_clone, write};

mod merged_names;
mod served_routes;

fn workspace(dir: &Path) -> Workspace {
    let path = dir.join("reading-list");
    let checkout = Checkout::new(
        "app".to_owned(),
        &dir.join("source"),
        path.join("app"),
        "reading-list".to_owned(),
        "refs/remotes/origin/main".to_owned(),
        unmade_clone(),
    );
    fs::create_dir_all(path.join("app")).unwrap();
    Workspace::new("reading-list".parse().unwrap(), path, vec![checkout])
}

#[test]
fn a_workspace_with_neither_file_is_bare() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    let inputs = workspace.manifest_inputs();
    assert_eq!(inputs.source(), ManifestSource::None);
    assert_eq!(inputs.chosen(), None);
    assert_eq!(workspace.manifest().unwrap(), None);
}

#[test]
fn the_checkouts_manifest_is_read_when_the_workspace_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = [\"api\"]\n");
    let inputs = workspace.manifest_inputs();
    assert_eq!(inputs.source(), ManifestSource::Repository);
    assert_eq!(inputs.repository, Some(workspace.path.join("app/mxv.toml")));
    assert_eq!(workspace.manifest().unwrap().unwrap().ports, ["api"]);
}

#[test]
fn the_workspace_manifest_wins_and_is_never_merged_with_the_checkouts() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = [\"api\"]\n");
    write(workspace.path.join("mxv.toml"), "ports = [\"web\"]\n");
    let inputs = workspace.manifest_inputs();
    assert_eq!(inputs.source(), ManifestSource::Workspace);
    assert_eq!(inputs.workspace, Some(workspace.path.join("mxv.toml")));
    assert_eq!(inputs.repository, Some(workspace.path.join("app/mxv.toml")));
    assert_eq!(
        inputs.chosen(),
        Some(workspace.path.join("mxv.toml").as_path())
    );
    assert_eq!(workspace.manifest().unwrap().unwrap().ports, ["web"]);
}

#[test]
fn an_invalid_workspace_manifest_fails_and_never_falls_back_to_the_checkouts() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = [\"api\"]\n");
    write(workspace.path.join("mxv.toml"), "ports = \n");
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.path, workspace.path.join("mxv.toml"));
}

#[test]
fn a_cwd_in_the_workspace_manifest_is_relative_to_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    fs::create_dir(workspace.path.join("app/web")).unwrap();
    write(
        workspace.path.join("mxv.toml"),
        "[processes.web]\nargv = [\"true\"]\ncwd = \"web\"\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.processes["web"].cwd, Path::new("web"));
}

#[test]
fn a_dangling_link_at_the_workspace_manifest_fails_as_unreadable_and_names_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = [\"api\"]\n");
    std::os::unix::fs::symlink(dir.path().join("gone.toml"), workspace.manifest_file()).unwrap();
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.path, workspace.manifest_file());
    let ManifestProblem::Unreadable { message } = &error.problem else {
        panic!("{error:?}");
    };
    assert!(message.contains("gone.toml"), "{message}");
}

#[test]
fn a_regular_workspace_manifest_is_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.manifest_file(), "disposable = [\"data/\"]\n");
    assert!(workspace.manifest_trusted());
}

#[test]
fn a_workspace_manifest_that_links_to_the_checkouts_is_read_and_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(
        workspace.path.join("app/mxv.toml"),
        "disposable = [\"data/\"]\n",
    );
    std::os::unix::fs::symlink("app/mxv.toml", workspace.manifest_file()).unwrap();
    assert_eq!(
        workspace.manifest_inputs().source(),
        ManifestSource::Workspace
    );
    assert_eq!(workspace.manifest().unwrap().unwrap().disposable.len(), 1);
    assert!(!workspace.manifest_trusted());
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test links the manifest a second time to build the untrusted case (KIT-DUR-1)"
)]
fn a_workspace_manifest_with_a_second_hard_link_is_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(
        workspace.path.join("app/mxv.toml"),
        "disposable = [\"data/\"]\n",
    );
    fs::hard_link(
        workspace.path.join("app/mxv.toml"),
        workspace.manifest_file(),
    )
    .unwrap();
    assert!(!workspace.manifest_trusted());
}

#[test]
fn a_record_whose_checkout_holds_the_workspace_manifests_path_has_no_workspace_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reading-list");
    fs::create_dir_all(&path).unwrap();
    // An old record whose checkout is the workspace's directory itself.
    let checkout = Checkout::new(
        "app".to_owned(),
        &dir.path().join("source"),
        path.clone(),
        "reading-list".to_owned(),
        "refs/remotes/origin/main".to_owned(),
        unmade_clone(),
    );
    let workspace = Workspace::new("reading-list".parse().unwrap(), path, vec![checkout]);
    write(workspace.manifest_file(), "disposable = [\"data/\"]\n");
    assert!(workspace.checkout_holds_manifest_file());
    let inputs = workspace.manifest_inputs();
    assert_eq!(inputs.workspace, None);
    assert_eq!(inputs.source(), ManifestSource::Repository);
    assert!(!workspace.manifest_trusted());
}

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

const API: &str = r#"ports = ["http"]

[processes.server]
argv = ["cargo", "run"]
cwd = "server"
env = { SELF = "http://127.0.0.1:{port.http}/{{x}}" }
ports = { PORT = "http" }
listen = "http"
depends_on = ["db"]

[containers.db]
image = "postgres:16.4"
ports = { 5432 = "http" }
"#;

#[test]
fn a_workspace_with_several_checkouts_merges_their_manifests_with_prefixed_names() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    fs::create_dir_all(workspace.path.join("api/server")).unwrap();
    write(
        workspace.path.join("api/mxv.toml"),
        API.replace("ports = { 5432 = \"http\" }\n", ""),
    );
    write(
        workspace.path.join("web/mxv.toml"),
        "ports = [\"http\"]\n\n[processes.server]\nargv = [\"npm\", \"run\", \"dev\"]\nports = { PORT = \"http\", API = \"http\" }\n",
    );
    let inputs = workspace.manifest_inputs();
    assert_eq!(inputs.source(), ManifestSource::Merged);
    assert_eq!(inputs.files().len(), 2);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.ports, ["api-http", "web-http"]);
    let server = &manifest.processes["api-server"];
    assert_eq!(server.cwd, workspace.path.join("api/server"));
    assert_eq!(server.ports["PORT"], "api-http");
    assert_eq!(server.listen.as_deref(), Some("api-http"));
    assert_eq!(texts(&server.depends_on), ["api-db"]);
    assert!(server.env["SELF"] == "http://127.0.0.1:{port.api-http}/{{x}}");
    assert!(manifest.containers.contains_key("api-db"));
    assert_eq!(
        manifest.processes["web-server"].cwd,
        workspace.path.join("web")
    );
}

#[test]
fn the_workspace_manifest_joins_the_checkouts_with_its_names_as_written_and_paths_from_the_workspace()
 {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), "ports = [\"http\"]\n");
    write(
        workspace.manifest_file(),
        "ports = [\"proxy\"]\n\n[processes.proxy]\nargv = [\"caddy\"]\ncwd = \"web\"\nenv = { API = \"{port.api-http}\" }\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.ports, ["proxy", "api-http"]);
    assert_eq!(manifest.processes["proxy"].cwd, workspace.path.join("web"));
}

#[test]
fn a_merged_manifest_names_the_file_that_declares_each_process() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(
        workspace.path.join("api/mxv.toml"),
        "[processes.server]\nargv = [\"cargo\", \"run\"]\n",
    );
    write(
        workspace.manifest_file(),
        "[processes.proxy]\nargv = [\"caddy\"]\ncwd = \"api\"\n",
    );

    let manifest = workspace.manifest().unwrap().unwrap();

    assert_eq!(
        manifest.declared_by,
        BTreeMap::from([
            (
                "api-server".parse().unwrap(),
                Holder::Checkout("api".to_owned())
            ),
            ("proxy".parse().unwrap(), Holder::Workspace),
        ])
    );
}

#[test]
fn the_manifest_of_a_workspace_with_one_checkout_names_its_checkout_for_its_processes() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(
        workspace.path.join("app/mxv.toml"),
        "[processes.server]\nargv = [\"cargo\", \"run\"]\n",
    );

    let manifest = workspace.manifest().unwrap().unwrap();

    assert_eq!(
        manifest.declared_by,
        BTreeMap::from([(
            "server".parse().unwrap(),
            Holder::Checkout("app".to_owned())
        )])
    );
}

#[test]
fn two_equal_merged_names_fail_with_a_name_clash_that_names_both_files() {
    let dir = tempfile::tempdir().unwrap();
    // The checkout `a-b` with the port `c`, and the checkout `a` with the
    // port `b-c`, both give `a-b-c`.
    let workspace = several(dir.path(), &["a-b", "a"]);
    write(workspace.path.join("a-b/mxv.toml"), "ports = [\"c\"]\n");
    write(workspace.path.join("a/mxv.toml"), "ports = [\"b-c\"]\n");
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.path, workspace.path.join("a/mxv.toml"));
    assert_eq!(
        error.problem,
        ManifestProblem::NameClash {
            name: "a-b-c".to_owned(),
            other: workspace.path.join("a-b/mxv.toml"),
        }
    );
}

#[test]
fn the_same_extra_host_in_two_checkouts_fails_with_a_name_clash_that_names_both_files() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    let manifest = "ports = [\"http\"]\nroutes = [\"http\"]\n\n[processes.server]\nargv = [\"serve\"]\nports = { PORT = \"http\" }\nlisten = \"http\"\nhosts = [\"local.app.example.com\"]\n";
    write(workspace.path.join("api/mxv.toml"), manifest);
    write(workspace.path.join("web/mxv.toml"), manifest);
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.path, workspace.path.join("web/mxv.toml"));
    assert_eq!(
        error.problem,
        ManifestProblem::NameClash {
            name: "local.app.example.com".to_owned(),
            other: workspace.path.join("api/mxv.toml"),
        }
    );
}

#[test]
fn a_broken_checkout_manifest_fails_the_workspace_manifest_read() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), "ports = [\"http\"]\n");
    write(workspace.path.join("web/mxv.toml"), "ports = [\n");
    write(workspace.manifest_file(), "ports = [\"web-http\"]\n");
    let error = workspace.workspace_manifest().unwrap_err();
    assert_eq!(error.path, workspace.path.join("web/mxv.toml"));
}

/// A manifest whose container `db` mounts the volume `data`, which phase
/// names `<workspace>.data` for every app of the workspace.
const DB: &str = "[containers.db]\nimage = \"postgres:16.4\"\nvolumes = { data = \"/var/lib/postgresql/data\" }\n\n[containers.replica]\nimage = \"postgres:16.4\"\nvolumes = { data = \"/var/lib/postgresql/data\" }\n";

#[test]
fn each_checkouts_volumes_carry_its_prefix_so_two_checkouts_never_share_one() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), DB);
    write(workspace.path.join("web/mxv.toml"), DB);
    let manifest = workspace.manifest().unwrap().unwrap();
    let volumes = |name: &str| {
        manifest.containers[name]
            .volumes
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(volumes("api-db"), ["api-data"]);
    assert_eq!(volumes("api-replica"), ["api-data"]);
    assert_eq!(volumes("web-db"), ["web-data"]);
}

#[test]
fn a_volume_that_two_files_declare_once_prefixed_fails_with_a_name_clash() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), DB);
    write(
        workspace.path.join("mxv.toml"),
        "[containers.cache]\nimage = \"redis:7.4\"\nvolumes = { api-data = \"/data\" }\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert_eq!(
        error.problem,
        ManifestProblem::NameClash {
            name: "api-data".to_owned(),
            other: workspace.path.join("mxv.toml"),
        }
    );
}

#[test]
fn a_unit_and_a_port_may_share_a_merged_name() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(
        workspace.path.join("api/mxv.toml"),
        "ports = [\"api\"]\n\n[processes.api]\nargv = [\"true\"]\nports = { PORT = \"api\" }\n",
    );
    assert!(
        workspace
            .manifest()
            .unwrap()
            .unwrap()
            .processes
            .contains_key("api-api")
    );
}

#[test]
fn a_merged_name_longer_than_a_manifest_name_may_be_is_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let long = "a".repeat(60);
    let workspace = several(dir.path(), &[long.as_str(), "web"]);
    write(
        workspace.path.join(&long).join("mxv.toml"),
        "ports = [\"http-port\"]\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert!(
        matches!(error.problem, ManifestProblem::Invalid { ref message } if message.contains("longer than 64")),
        "{error}"
    );
}

#[test]
fn a_checkout_prefix_is_its_folder_in_lower_case_with_other_characters_written_as_dashes() {
    assert_eq!(crate::lookup::checkout_prefix("Web.App"), "web-app");
    assert_eq!(crate::lookup::checkout_prefix("api_v2"), "api_v2");
}

#[test]
fn a_workspace_with_one_checkout_keeps_its_names_without_a_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = [\"api\"]\n");
    assert_eq!(workspace.manifest().unwrap().unwrap().ports, ["api"]);
    assert_eq!(workspace.manifest_inputs().files().len(), 1);
}

/// A manifest whose process `worker` needs the dynamodb service `store`.
const STORE: &str = "[service.store]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"pk:S\" }\nenv = { INBOX_TABLE = \"{table.inbox}\" }\n\n[processes.worker]\nargv = [\"worker\"]\nneeds = [\"store\"]\n";

#[test]
fn two_checkouts_that_declare_one_service_alike_share_it_and_its_backend() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), STORE);
    write(workspace.path.join("web/mxv.toml"), STORE);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.services.keys().collect::<Vec<_>>(), ["store"]);
    assert_eq!(manifest.processes["api-worker"].needs, ["store"]);
    assert_eq!(manifest.processes["web-worker"].needs, ["store"]);
    assert_eq!(manifest.ledger_ports(), ["mxv-dynamodb"]);
}

#[test]
fn two_checkouts_that_declare_one_service_differently_fail_with_a_name_clash() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), STORE);
    write(
        workspace.path.join("web/mxv.toml"),
        "[service.store]\nkind = \"s3\"\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert_eq!(
        error.problem,
        ManifestProblem::NameClash {
            name: "store".to_owned(),
            other: workspace.path.join("api/mxv.toml"),
        }
    );
}

#[test]
fn two_checkouts_whose_services_declare_one_table_differently_fail_with_a_service_clash() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), STORE);
    write(
        workspace.path.join("web/mxv.toml"),
        "[service.db]\nkind = \"dynamodb\"\ntables.inbox = { hash = \"id:N\" }\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.path, workspace.path.join("web/mxv.toml"));
    assert!(
        matches!(&error.problem, ManifestProblem::ServiceClash { name, .. } if name == "inbox"),
        "{error}"
    );
}

#[test]
fn the_workspace_manifest_may_need_a_service_that_a_checkout_declares() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), STORE);
    write(
        workspace.path.join("mxv.toml"),
        "[processes.tests]\nargv = [\"tests\"]\nneeds = [\"store\"]\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.processes["tests"].needs, ["store"]);
}

#[test]
fn a_checkout_folder_that_gives_its_names_the_mxv_prefix_fails_as_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["mxv", "web"]);
    write(
        workspace.path.join("mxv/mxv.toml"),
        "[processes.api]\nargv = [\"api\"]\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::Invalid { message } if message.contains("`mxv-api`")),
        "{error}"
    );
}

#[test]
fn a_checkout_folder_cannot_give_a_unit_the_name_of_a_task_entry() {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["mxv", "MXV", "mxv-task"] {
        let workspace = several(&dir.path().join(folder), &[folder, "web"]);
        write(
            workspace.path.join(folder).join("mxv.toml"),
            "[processes.task-report]\nargv = [\"api\"]\n",
        );
        let error = workspace.manifest().unwrap_err();
        assert!(
            matches!(&error.problem, ManifestProblem::Invalid { message } if message.contains("which mxv keeps")),
            "{error}"
        );
    }
}

const TASK: &str = "[tasks.check]\nargv = [\"true\"]\n";

fn two_checkouts(dir: &Path) -> Workspace {
    let path = dir.join("reading-list");
    let checkout = |folder: &str| {
        fs::create_dir_all(path.join(folder)).unwrap();
        Checkout::new(
            folder.to_owned(),
            &dir.join("source"),
            path.join(folder),
            "reading-list".to_owned(),
            "refs/remotes/origin/main".to_owned(),
            unmade_clone(),
        )
    };
    let checkouts = vec![checkout("api"), checkout("web")];
    Workspace::new("reading-list".parse().unwrap(), path, checkouts)
}

#[test]
fn one_checkout_has_one_task_home_from_the_manifest_it_reads() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), TASK);
    let homes = workspace.task_homes().unwrap();
    assert_eq!(homes.len(), 1);
    assert_eq!(homes[0].checkout.as_deref(), Some("app"));
    assert_eq!(homes[0].root, workspace.path.join("app"));
    assert_eq!(homes[0].tasks.len(), 1);
}

#[test]
fn a_bare_checkout_still_has_a_task_home_so_mise_can_list_its_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let homes = workspace(dir.path()).task_homes().unwrap();
    assert_eq!(homes.len(), 1);
    assert!(homes[0].tasks.is_empty());
}

#[test]
fn a_checkout_of_several_names_its_own_ports_and_their_merged_names() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = two_checkouts(dir.path());
    write(workspace.path.join("api/mxv.toml"), "ports = [\"web\"]\n");
    let homes = workspace.task_homes().unwrap();
    let api = homes
        .iter()
        .find(|home| home.checkout.as_deref() == Some("api"))
        .unwrap();
    assert_eq!(
        api.own_ports,
        BTreeMap::from([("web".to_owned(), "api-web".to_owned())])
    );
}

#[test]
fn several_checkouts_keep_each_files_tasks_apart_and_the_merged_manifest_holds_none() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = two_checkouts(dir.path());
    write(workspace.path.join("api/mxv.toml"), TASK);
    write(workspace.path.join("web/mxv.toml"), TASK);
    write(workspace.path.join("mxv.toml"), TASK);
    let homes = workspace.task_homes().unwrap();
    let places: Vec<Option<&str>> = homes.iter().map(|home| home.checkout.as_deref()).collect();
    assert_eq!(places, [None, Some("api"), Some("web")]);
    assert!(homes.iter().all(|home| home.tasks.len() == 1));
    assert!(workspace.manifest().unwrap().unwrap().tasks.is_empty());
}

const AWS: &str = "[secrets.aws]\ncheck = [\"aws\", \"sts\"]\nsign_in = \"aws sso login\"\n";

#[test]
fn a_workspace_with_several_checkouts_reads_the_secrets_of_every_manifest_in_name_order() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), AWS);
    write(
        workspace.path.join("web/mxv.toml"),
        "[secrets.op]\ncheck = [\"op\", \"read\"]\nsign_in = \"op signin\"\n",
    );
    let secrets = workspace.secrets().unwrap();
    let names: Vec<&str> = secrets.iter().map(|(name, _, _)| name.as_str()).collect();
    assert_eq!(names, ["aws", "op"]);
    assert_eq!(secrets[0].2, workspace.path.join("api"));
    assert_eq!(secrets[1].2, workspace.path.join("web"));
}

#[test]
fn a_secret_that_two_manifests_declare_alike_appears_once() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), AWS);
    write(workspace.path.join("web/mxv.toml"), AWS);
    assert_eq!(workspace.secrets().unwrap().len(), 1);
}

#[test]
fn a_secret_name_that_two_manifests_declare_differently_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), AWS);
    write(
        workspace.path.join("web/mxv.toml"),
        "[secrets.aws]\ncheck = [\"other\"]\nsign_in = \"aws sso login\"\n",
    );
    let error = workspace.secrets().unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::Invalid { message } if message.contains("`aws`") || message.contains("aws")),
        "{error:?}"
    );
}

#[test]
fn a_workspace_with_no_manifest_declares_no_secret() {
    let dir = tempfile::tempdir().unwrap();
    assert!(workspace(dir.path()).secrets().unwrap().is_empty());
}

#[test]
fn the_approval_scope_lists_the_checkouts_repositories_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["web", "api"]);
    let scope = workspace.approval_scope();
    let lines: Vec<&str> = scope.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].ends_with("api") && lines[1].ends_with("web"),
        "{scope}"
    );
}

#[test]
fn each_checkouts_starmap_file_is_absolute_below_its_own_checkout_in_the_merged_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    for folder in ["api", "web"] {
        fs::create_dir_all(workspace.path.join(folder).join("cli")).unwrap();
        write(workspace.path.join(folder).join("cli/starmap.toml"), "");
        write(
            workspace.path.join(folder).join("mxv.toml"),
            "[processes.cli]\nargv = [\"true\"]\nstarmap = \"./cli/starmap.toml\"\n",
        );
    }
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.processes["api-cli"].starmap,
        Some(workspace.path.join("api/cli/starmap.toml"))
    );
    assert_eq!(
        manifest.processes["web-cli"].starmap,
        Some(workspace.path.join("web/cli/starmap.toml"))
    );
}

#[test]
fn a_workspace_manifests_starmap_file_is_absolute_below_the_workspace_directory() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("web/starmap.toml"), "");
    write(
        workspace.manifest_file(),
        "[processes.proxy]\nargv = [\"caddy\"]\nstarmap = \"web/starmap.toml\"\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.processes["proxy"].starmap,
        Some(workspace.path.join("web/starmap.toml"))
    );
}

#[test]
fn a_workspace_manifests_starmap_file_in_no_checkout_fails_as_invalid_with_its_line() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("starmap.toml"), "");
    write(
        workspace.manifest_file(),
        "[processes.proxy]\nargv = [\"caddy\"]\nstarmap = \"starmap.toml\"\n",
    );
    let error = workspace.manifest().unwrap_err();
    assert_eq!(error.line, Some(3), "{error:?}");
    assert!(
        matches!(&error.problem, ManifestProblem::Invalid { message } if message.contains("none of the workspace's checkouts")),
        "{error:?}"
    );
}

#[test]
fn a_single_checkouts_starmap_file_stays_relative_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    let checkout = workspace.path.join("app");
    write(checkout.join("starmap.toml"), "");
    write(
        checkout.join("mxv.toml"),
        "[processes.cli]\nargv = [\"true\"]\nstarmap = \"starmap.toml\"\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.processes["cli"].starmap.as_deref(),
        Some(Path::new("starmap.toml"))
    );
}

/// Returns the error or the manifest of a workspace of the checkouts `api`
/// and `web` whose workspace manifest names `web/link/starmap.toml`, where
/// `web/link` is a symbolic link to `target`.
fn starmap_through_link(
    target: &str,
) -> (
    tempfile::TempDir,
    Result<Option<crate::Manifest>, crate::ManifestError>,
) {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/starmap.toml"), "");
    fs::create_dir_all(workspace.path.join("web/specs")).unwrap();
    write(workspace.path.join("web/specs/starmap.toml"), "");
    std::os::unix::fs::symlink(target, workspace.path.join("web/link")).unwrap();
    write(
        workspace.manifest_file(),
        "[processes.proxy]\nargv = [\"caddy\"]\nstarmap = \"web/link/starmap.toml\"\n",
    );
    let read = workspace.manifest();
    (dir, read)
}

#[test]
fn a_workspace_manifests_starmap_file_that_a_link_moves_into_another_checkout_is_refused_as_a_link()
{
    let (_dir, read) = starmap_through_link("../api");
    let error = read.unwrap_err();
    assert_eq!(error.line, Some(3), "{error:?}");
    assert_eq!(
        error.problem,
        ManifestProblem::StarmapFile {
            unit: "proxy".to_owned(),
            file: "web/link/starmap.toml".into(),
            found: crate::StarmapFound::Link,
        }
    );
}

#[test]
fn a_workspace_manifests_starmap_file_whose_link_stays_inside_its_checkout_is_accepted() {
    let (dir, read) = starmap_through_link("specs");
    let manifest = read.unwrap().unwrap();
    assert_eq!(
        manifest.processes["proxy"].starmap,
        Some(dir.path().join("triage/web/link/starmap.toml"))
    );
}

/// Returns the need of `holder` in `manifest`, by name and `from`.
fn needs_held(manifest: &crate::manifest::Manifest, holder: &Holder) -> Vec<(String, String)> {
    manifest
        .needs
        .get(holder)
        .map(|declared| {
            declared
                .needs
                .iter()
                .map(|need| (need.name.clone(), need.from.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// A need of the dispatcher's `http`.
const NEEDS_DISPATCHER: &str =
    "[needs.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n";

#[test]
fn the_merged_manifest_keeps_each_files_needs_under_its_checkout_or_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["harness", "agent"]);
    write(workspace.path.join("harness/mxv.toml"), NEEDS_DISPATCHER);
    write(
        workspace.path.join("agent/mxv.toml"),
        "[needs.auth-api]\nrepo = \"github.com/acme/auth\"\nfrom = \"api\"\n",
    );
    write(
        workspace.manifest_file(),
        "[needs.billing-api]\nrepo = \"github.com/acme/billing\"\nfrom = \"api\"\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        needs_held(&manifest, &Holder::Checkout("harness".to_owned())),
        [("dispatcher-http".to_owned(), "http".to_owned())]
    );
    assert_eq!(
        needs_held(&manifest, &Holder::Checkout("agent".to_owned())),
        [("auth-api".to_owned(), "api".to_owned())]
    );
    assert_eq!(
        needs_held(&manifest, &Holder::Workspace),
        [("billing-api".to_owned(), "api".to_owned())]
    );
    assert_eq!(manifest.needs.len(), 3);
}

#[test]
fn a_workspace_of_one_checkout_holds_the_checkouts_needs_under_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), NEEDS_DISPATCHER);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        needs_held(&manifest, &Holder::Checkout("app".to_owned())),
        [("dispatcher-http".to_owned(), "http".to_owned())]
    );
    assert_eq!(manifest.needs.len(), 1);
}

#[test]
fn a_workspace_of_one_checkout_holds_the_workspace_manifests_needs_under_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), "ports = []\n");
    write(workspace.manifest_file(), NEEDS_DISPATCHER);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        needs_held(&manifest, &Holder::Workspace),
        [("dispatcher-http".to_owned(), "http".to_owned())]
    );
}

/// A manifest whose process `web` and task `migrate` need the postgres
/// service `db`, whose `env` binds `DB_NAME` to its database's name.
const POSTGRES: &str = "[service.db]\nkind = \"postgres\"\nenv = { DB_NAME = \"{database}\" }\n\n[processes.web]\nargv = [\"web\"]\nneeds = [\"db\"]\n\n[tasks.migrate]\nargv = [\"migrate\"]\nneeds = [\"db\"]\n";

#[test]
fn two_checkouts_that_each_declare_a_postgres_service_db_get_two_databases() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), POSTGRES);
    write(workspace.path.join("web/mxv.toml"), POSTGRES);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.services.keys().collect::<Vec<_>>(),
        ["api-db", "web-db"]
    );
    assert_eq!(manifest.processes["api-web"].needs, ["api-db"]);
    assert_eq!(manifest.processes["web-web"].needs, ["web-db"]);
    // `db` was the database of both, so neither takes its data.
    assert!(manifest.former_databases.renamed.is_empty());
    let shared = &manifest.former_databases.shared["db"];
    assert_eq!(shared.checkouts, ["api", "web"]);
    assert_eq!(shared.databases, ["api-db", "web-db"]);
    let homes = workspace.task_homes().unwrap();
    let needs: Vec<&[String]> = homes
        .iter()
        .map(|home| home.tasks.values().next().unwrap().needs.as_slice())
        .collect();
    assert_eq!(needs, [["api-db"], ["web-db"]]);
}

#[test]
fn a_postgres_service_of_the_workspace_manifest_keeps_its_name_and_both_checkouts_share_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), "ports = [\"http\"]\n");
    write(
        workspace.path.join("mxv.toml"),
        "[service.db]\nkind = \"postgres\"\n\n[processes.api]\nargv = [\"api\"]\ncwd = \"api\"\nneeds = [\"db\"]\n\n[processes.site]\nargv = [\"site\"]\ncwd = \"web\"\nneeds = [\"db\"]\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.services.keys().collect::<Vec<_>>(), ["db"]);
    assert_eq!(manifest.processes["api"].needs, ["db"]);
    assert_eq!(manifest.processes["site"].needs, ["db"]);
    assert_eq!(
        manifest.former_databases,
        crate::manifest::FormerDatabases::default()
    );
}

#[test]
fn a_checkout_that_alone_declared_a_postgres_service_names_its_former_database() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), POSTGRES);
    write(workspace.path.join("web/mxv.toml"), "ports = [\"http\"]\n");
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.former_databases.renamed,
        BTreeMap::from([("api-db".to_owned(), "db".to_owned())])
    );
    assert!(manifest.former_databases.shared.is_empty());
}

#[test]
fn a_bare_name_that_the_workspace_manifest_also_declares_is_no_former_database() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = several(dir.path(), &["api", "web"]);
    write(workspace.path.join("api/mxv.toml"), POSTGRES);
    write(
        workspace.path.join("mxv.toml"),
        "[service.db]\nkind = \"postgres\"\n",
    );
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.services.keys().collect::<Vec<_>>(),
        ["api-db", "db"]
    );
    assert_eq!(
        manifest.former_databases,
        crate::manifest::FormerDatabases::default()
    );
}

/// Returns the manifest error of a workspace whose checkouts are a folder
/// of `bytes` bytes, whose manifest declares the postgres service `db`,
/// and `web`.
fn prefixed_postgres(dir: &Path, bytes: usize) -> Result<(), crate::manifest::ManifestError> {
    let long = "a".repeat(bytes);
    let workspace = several(dir, &[long.as_str(), "web"]);
    write(
        workspace.path.join(&long).join("mxv.toml"),
        "[service.db]\nkind = \"postgres\"\n",
    );
    workspace.manifest().map(drop)
}

#[test]
fn a_prefixed_postgres_service_over_56_bytes_is_refused_and_names_as() {
    let dir = tempfile::tempdir().unwrap();
    // A folder of 54 bytes, a dash and `db` make 57 bytes.
    let error = prefixed_postgres(dir.path(), 54).unwrap_err();
    let long = "a".repeat(54);
    assert_eq!(
        error.problem,
        ManifestProblem::PostgresNameTooLong {
            checkout: long.clone(),
            service: format!("{long}-db"),
        }
    );
    assert_eq!(
        error.path,
        dir.path().join("triage").join(&long).join("mxv.toml")
    );
    assert_eq!(
        error.to_string(),
        format!(
            "mxv.toml of the checkout \"{long}\": the postgres service `{long}-db` has a merged name of 57 bytes, more than the 56 that its group role leaves within PostgreSQL's limit of 63"
        )
    );
}

#[test]
fn a_prefixed_postgres_service_of_56_bytes_parses() {
    let dir = tempfile::tempdir().unwrap();
    prefixed_postgres(dir.path(), 53).unwrap();
}

#[test]
fn a_one_checkout_workspace_keeps_its_bare_database_name() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = workspace(dir.path());
    write(workspace.path.join("app/mxv.toml"), POSTGRES);
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(manifest.services.keys().collect::<Vec<_>>(), ["db"]);
    assert_eq!(manifest.processes["web"].needs, ["db"]);
    assert_eq!(
        manifest.former_databases,
        crate::manifest::FormerDatabases::default()
    );
    let homes = workspace.task_homes().unwrap();
    assert_eq!(homes[0].tasks.values().next().unwrap().needs, ["db"]);
}
