//! The tests of workspaces that hold several repositories.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use tempfile::TempDir;

use crate::archive::ArchiveId;
use crate::error::Error;
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::needs::follow::Holder;
use crate::record::{MULTI_CHECKOUT_RECORD_VERSION, Made, Workspace, WorkspaceState};
use crate::store::Store;
use crate::testing::{Fixture, fixture_named, git, push_branch, write};
use crate::workspaces::tests::Scripted;
use crate::workspaces::{
    AddOutcome, Allow, Mode, NewOutcome, RemovalOutcome, RemovalPlan, Repo, RepoSource, Workspaces,
};

/// Two fixture repositories, `api` and `web`, and workspaces of clones
/// whose root, store and mirrors live in a temporary directory.
pub(super) struct Setup {
    pub(super) api: Fixture,
    pub(super) web: Fixture,
    pub(super) root: PathBuf,
    state: PathBuf,
    _dir: TempDir,
    pub(super) workspaces: Workspaces<Git>,
}

pub(super) fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let workspaces =
        Workspaces::new(Store::new(base.join("state")), Git).with_mirrors(base.join("mirrors"));
    Setup {
        api: fixture_named("api"),
        web: fixture_named("web"),
        root: base.join("mxv"),
        state: base.join("state"),
        _dir: dir,
        workspaces,
    }
}

pub(super) fn name(text: &str) -> WorkspaceName {
    text.parse().unwrap()
}

pub(super) fn created(setup: &Setup, text: &str, repos: &[Repo]) -> Workspace {
    let outcome = setup
        .workspaces
        .create_repos(&setup.root, &name(text), repos, Mode::Change, None)
        .unwrap();
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

fn both(setup: &Setup) -> Vec<Repo> {
    vec![Repo::new(&setup.api.clone), Repo::new(&setup.web.clone)]
}

fn branch(checkout: &Path) -> String {
    git(checkout, &["branch", "--show-current"])
        .trim()
        .to_owned()
}

#[test]
fn a_workspace_of_two_repositories_holds_a_clone_of_each_in_a_folder_named_after_it_on_the_workspace_branch()
 {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    let folder = setup.root.join("triage");
    assert_eq!(workspace.checkouts.len(), 2);
    for (checkout, repo) in workspace.checkouts.iter().zip(["api", "web"]) {
        assert_eq!(checkout.name, repo);
        assert_eq!(checkout.path, folder.join(repo));
        assert!(checkout.path.join(".git").is_dir());
        assert_eq!(branch(&checkout.path), "triage");
    }
    let record = fs::read_to_string(setup.state.join("triage.json")).unwrap();
    assert!(record.contains("\"version\": 4"), "{record}");
}

#[test]
fn the_single_repository_form_keeps_its_checkout_and_record_version() {
    let setup = setup();
    let workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    assert_eq!(workspace.checkouts[0].path, setup.root.join("triage/api"));
    let record = fs::read_to_string(setup.state.join("triage.json")).unwrap();
    assert!(record.contains("\"version\": 3"), "{record}");
}

#[test]
fn two_repositories_with_the_same_name_are_refused_unless_one_gets_another_folder() {
    let setup = setup();
    let other = fixture_named("api");
    let repos = [Repo::new(&setup.api.clone), Repo::new(&other.clone)];
    let outcome = setup
        .workspaces
        .create_repos(&setup.root, &name("triage"), &repos, Mode::Change, None)
        .unwrap();
    let NewOutcome::FolderTaken {
        index,
        folder,
        repository,
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!((index, folder.as_str()), (1, "api"));
    assert_eq!(repository, other.clone);
    assert!(!setup.root.join("triage").exists());
    let renamed = [
        Repo::new(&setup.api.clone),
        Repo::named(&other.clone, "api-two").unwrap(),
    ];
    let workspace = created(&setup, "triage", &renamed);
    assert_eq!(workspace.checkouts[1].name, "api-two");
    assert!(setup.root.join("triage/api-two/.git").is_dir());
}

#[test]
fn a_folder_is_refused_when_it_names_a_file_that_mxv_writes() {
    assert!(Repo::named("/src/app", "mxv.toml").is_err());
    assert!(Repo::named("/src/app", "Upper").is_err());
    assert!(Repo::named("/src/app", "app.v2").is_ok());
}

#[test]
fn a_failed_second_clone_deletes_the_first_and_the_record() {
    let setup = setup();
    fs::remove_dir_all(&setup.web.origin).unwrap();
    let error = setup
        .workspaces
        .create_repos(
            &setup.root,
            &name("triage"),
            &both(&setup),
            Mode::Change,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(error, crate::error::Error::MirrorFetchFailed { .. }),
        "{error:?}"
    );
    assert!(!setup.root.join("triage").exists());
    assert!(!setup.state.join("triage.json").exists());
}

/// Counts the fetches that have begun, and wakes the ones that wait for
/// another.
struct Begun(Mutex<usize>, Condvar);

impl Begun {
    const fn none() -> Self {
        Self(Mutex::new(0), Condvar::new())
    }

    /// Notes that a fetch has begun.
    fn note(&self) {
        *self.0.lock().unwrap() += 1;
        self.1.notify_all();
    }

    /// Waits until `count` fetches have begun, and returns the failure of
    /// the fetch of `mirror` when they have not after 5 seconds.
    fn wait_for(&self, count: usize, mirror: &Path) -> Option<Error> {
        let begun = self.0.lock().unwrap();
        let (_begun, waited) = self
            .1
            .wait_timeout_while(begun, Duration::from_secs(5), |begun| *begun < count)
            .unwrap();
        waited.timed_out().then(|| fetch_failed(mirror))
    }
}

/// Returns a failure of the fetch of `mirror`.
fn fetch_failed(mirror: &Path) -> Error {
    Error::TimedOut {
        operation: "fetch mirror",
        dir: mirror.to_path_buf(),
        deadline: Duration::from_secs(5),
    }
}

/// Returns workspaces with the root, store and mirrors of `setup` that run
/// `before` with each mirror before its fetch.
fn before_each_fetch(setup: &Setup, before: fn(&Path) -> Option<Error>) -> Workspaces<Scripted> {
    let mut backend = Scripted::plain();
    backend.before_mirror_fetch = before;
    let mirrors = setup.state.with_file_name("mirrors");
    Workspaces::new(Store::new(setup.state.clone()), backend).with_mirrors(mirrors)
}

/// Returns the repository of `fixture` by the URL of its origin.
fn origin_of(fixture: &Fixture) -> Repo {
    let url = format!("file://{}", fixture.origin.display());
    Repo::of(
        RepoSource::from_argument(url).unwrap(),
        crate::ChosenBy::Person,
    )
}

/// Checks that `workspaces` makes `triage` of `repos`, with the checkouts in
/// their order.
fn makes_both(setup: &Setup, workspaces: &Workspaces<Scripted>, repos: &[Repo], order: [&str; 2]) {
    let outcome = workspaces
        .create_repos(&setup.root, &name("triage"), repos, Mode::Change, None)
        .unwrap();
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(workspace.checkouts.len(), 2);
    for (checkout, folder) in workspace.checkouts.iter().zip(order) {
        assert_eq!(checkout.name, folder);
        assert!(checkout.commit.is_some(), "{checkout:?}");
        assert_eq!(branch(&checkout.path), "triage");
    }
}

#[test]
fn two_origins_are_fetched_at_the_same_time() {
    static BEGUN: Begun = Begun::none();
    let setup = setup();
    let workspaces = before_each_fetch(&setup, |mirror| {
        BEGUN.note();
        BEGUN.wait_for(2, mirror)
    });
    makes_both(&setup, &workspaces, &both(&setup), ["api", "web"]);
}

#[test]
fn two_origins_that_the_plan_fetches_are_fetched_at_the_same_time() {
    static BEGUN: Begun = Begun::none();
    let setup = setup();
    let workspaces = before_each_fetch(&setup, |mirror| {
        BEGUN.note();
        BEGUN.wait_for(2, mirror)
    });
    let folder = |fixture: &Fixture, folder: &str| origin_of(fixture).with_folder(folder).unwrap();
    let repos = [folder(&setup.web, "web"), folder(&setup.api, "api")];
    makes_both(&setup, &workspaces, &repos, ["web", "api"]);
}

#[test]
fn of_two_origins_that_fail_the_first_one_given_is_reported_and_nothing_is_left() {
    /// The directory that holds the origin of the first repository, which is
    /// part of the path of its mirror.
    static FIRST: OnceLock<String> = OnceLock::new();
    /// The mirror of the second repository, once its fetch has begun.
    static SECOND: Mutex<Option<PathBuf>> = Mutex::new(None);
    static SECOND_BEGUN: Condvar = Condvar::new();
    let setup = setup();
    let directory = setup.api.origin.parent().unwrap().file_name().unwrap();
    // A mirror's path encodes the dot that a temporary directory starts with.
    let first = directory.to_str().unwrap().trim_start_matches('.');
    FIRST.set(first.to_owned()).unwrap();
    let workspaces = before_each_fetch(&setup, |mirror| {
        if mirror.to_str().unwrap().contains(FIRST.get().unwrap()) {
            // The second origin fails first: its thread holds the lock of its
            // mirror until its fetch has failed.
            let wait = Duration::from_secs(5);
            let (second, _) = SECOND_BEGUN
                .wait_timeout_while(SECOND.lock().unwrap(), wait, |second| second.is_none())
                .unwrap();
            let mut lock = second.clone().unwrap().into_os_string();
            lock.push(".lock");
            drop(crate::store::lock(Path::new(&lock), wait).unwrap());
        } else {
            *SECOND.lock().unwrap() = Some(mirror.to_path_buf());
            SECOND_BEGUN.notify_all();
        }
        Some(fetch_failed(mirror))
    });
    let folder = |fixture: &Fixture, folder: &str| origin_of(fixture).with_folder(folder).unwrap();
    let origins = vec![folder(&setup.api, "api"), folder(&setup.web, "web")];
    for repos in [both(&setup), origins] {
        *SECOND.lock().unwrap() = None;
        let error = workspaces
            .create_repos(&setup.root, &name("triage"), &repos, Mode::Change, None)
            .unwrap_err();
        let Error::TimedOut { dir, .. } = &error else {
            panic!("{error:?}");
        };
        assert!(dir.to_str().unwrap().contains(first), "{error:?}");
        assert!(!setup.root.join("triage").exists());
        assert!(!setup.state.join("triage.json").exists());
    }
}

#[test]
fn two_checkouts_of_one_origin_each_keep_their_own_default_branch_beside_a_third_of_another() {
    let setup = setup();
    // A fetch points the mirror's `HEAD` at the default branch that the
    // person's repository names, and these two name different ones.
    push_branch(&setup.api, "develop");
    let parent = setup.api.clone.parent().unwrap();
    git(parent, &["clone", "--quiet", "origin.git", "second"]);
    let second = parent.join("second");
    git(&second, &["remote", "set-head", "origin", "develop"]);
    let repos = [
        Repo::new(&setup.api.clone),
        Repo::named(&second, "api-two").unwrap(),
        Repo::new(&setup.web.clone),
    ];
    let workspace = created(&setup, "triage", &repos);
    let mirrors: Vec<&Path> = workspace
        .checkouts
        .iter()
        .map(|checkout| checkout.mirror().unwrap())
        .collect();
    assert_eq!(mirrors[0], mirrors[1]);
    assert_ne!(mirrors[0], mirrors[2]);
    for (checkout, default) in workspace.checkouts.iter().zip(["main", "develop", "main"]) {
        assert!(checkout.commit.is_some(), "{checkout:?}");
        assert_eq!(branch(&checkout.path), "triage");
        let head = git(
            &checkout.path,
            &["symbolic-ref", "refs/remotes/origin/HEAD"],
        );
        assert_eq!(head.trim(), format!("refs/remotes/origin/{default}"));
    }
}

#[test]
fn the_agents_file_lists_every_checkout_with_its_path_and_origin() {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    let agents = fs::read_to_string(workspace.agents_file()).unwrap();
    for (checkout, fixture) in workspace.checkouts.iter().zip([&setup.api, &setup.web]) {
        assert!(
            agents.contains(&format!("Its path is `{}`", checkout.path.display())),
            "{agents}"
        );
        assert!(
            agents.contains(&format!("its origin is `{}`", fixture.origin.display())),
            "{agents}"
        );
    }
}

#[test]
fn add_clones_the_repository_on_the_workspace_branch_and_rewrites_the_agents_file_and_record() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let web = &workspace.checkouts[1];
    assert_eq!(web.path, setup.root.join("triage/web"));
    assert_eq!(branch(&web.path), "triage");
    assert!(web.commit.is_some());
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts.len(), 2);
    assert_eq!(read.version, MULTI_CHECKOUT_RECORD_VERSION);
    let agents = fs::read_to_string(workspace.agents_file()).unwrap();
    assert!(agents.contains("`web/`"), "{agents}");
}

#[test]
fn a_dry_run_of_add_changes_nothing() {
    let setup = setup();
    let before = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::DryRun,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Planned(ref planned) if planned.checkouts.len() == 2));
    assert!(!setup.root.join("triage/web").exists());
    assert_eq!(
        setup.workspaces.find(&name("triage")).unwrap().unwrap(),
        before
    );
}

#[test]
fn add_refuses_a_folder_that_a_checkout_holds() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let other = fixture_named("api");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&other.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::FolderTaken { ref folder, .. } if folder == "api"),
        "{outcome:?}"
    );
}

#[test]
fn provider_folder_says_why_add_would_refuse_a_folder() {
    let setup = setup();
    // The one checkout of a workspace keeps the capital of its repository.
    let api = fixture_named("Api");
    let workspace = created(&setup, "triage", &[Repo::new(&api.clone)]);
    let holder = |folder: &str| {
        setup
            .workspaces
            .provider_folder(&workspace, folder)
            .unwrap()
    };
    assert_eq!(holder("api"), Some(Holder::Checkout));
    assert_eq!(holder("web"), None);
    fs::create_dir(setup.root.join("triage/web")).unwrap();
    assert_eq!(holder("web"), Some(Holder::Path));
    for folder in ["mxv.toml", "Web", ".git"] {
        assert!(
            matches!(holder(folder), Some(Holder::Invalid(_))),
            "{folder}"
        );
    }
}

#[test]
fn add_refuses_a_repository_with_a_branch_named_after_the_workspace() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    git(&setup.web.clone, &["branch", "triage"]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::BranchTaken { ref branch, .. } if branch == "triage"),
        "{outcome:?}"
    );
}

#[test]
fn a_failed_add_deletes_the_new_clone_and_restores_the_record() {
    let setup = setup();
    let before = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let agents = fs::read_to_string(before.agents_file()).unwrap();
    fs::remove_dir_all(&setup.web.origin).unwrap();
    assert!(
        setup
            .workspaces
            .add(
                &name("triage"),
                &Repo::new(&setup.web.clone),
                Mode::Change,
                None
            )
            .is_err()
    );
    assert!(!setup.root.join("triage/web").exists());
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts, before.checkouts);
    assert_eq!(read.version, 3);
    assert_eq!(fs::read_to_string(before.agents_file()).unwrap(), agents);
}

#[test]
fn add_moves_the_ports_of_the_first_checkouts_manifest_to_their_prefixed_names_and_releases_the_rest()
 {
    let setup = setup();
    let mut workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    write(
        workspace.checkouts[0].path.join("mxv.toml"),
        "ports = [\"http\"]\n",
    );
    workspace.ports.insert("http".to_owned(), 21000);
    workspace.ports.insert("gone".to_owned(), 21001);
    setup.workspaces.store.update(&mut workspace).unwrap();
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let expected: std::collections::BTreeMap<String, u16> =
        [("api-http".to_owned(), 21000)].into_iter().collect();
    assert_eq!(workspace.ports, expected);
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.ports, expected);
}

#[test]
fn add_refuses_a_workspace_of_one_checkout_with_a_workspace_manifest_unless_given_the_next_one() {
    let setup = setup();
    let workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let text = "disposable = [\"web/coverage/\"]\n\n[processes.server]\nargv = [\"true\"]\n";
    write(workspace.manifest_file(), text);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::ManifestNeeded {
        folder, manifest, ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(folder, "api");
    assert_eq!(manifest, workspace.manifest_file());
    assert!(!setup.root.join("triage/web").exists());
    assert_eq!(fs::read_to_string(workspace.manifest_file()).unwrap(), text);
}

#[test]
fn add_installs_the_given_workspace_manifest_with_paths_relative_to_the_workspace() {
    let setup = setup();
    let mut workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    write(
        workspace.manifest_file(),
        "ports = [\"http\"]\n\n[processes.server]\nargv = [\"true\"]\n",
    );
    workspace.ports.insert("http".to_owned(), 21000);
    setup.workspaces.store.update(&mut workspace).unwrap();
    let next = "ports = [\"http\"]\ndisposable = [\"web/coverage/\"]\n\n[processes.server]\nargv = [\"true\"]\ncwd = \"api\"\n";
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            Some(&next.into()),
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(fs::read_to_string(workspace.manifest_file()).unwrap(), next);
    assert_eq!(workspace.ports.get("http"), Some(&21000));
    let manifest = workspace.manifest().unwrap().unwrap();
    assert_eq!(
        manifest.processes["server"].cwd,
        setup.root.join("triage/api")
    );
    assert_eq!(
        manifest
            .disposable
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["web/coverage/"]
    );
}

#[test]
fn add_refuses_a_given_workspace_manifest_that_the_merged_manifest_rejects_and_changes_nothing() {
    let setup = setup();
    let before = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let next = "[processes.server]\nargv = [\"true\"]\ndepends_on = [\"web-missing\"]\n";
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            Some(&next.into()),
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ManifestRefused(_)),
        "{outcome:?}"
    );
    assert!(!setup.root.join("triage/web").exists());
    assert!(!before.manifest_file().exists());
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts, before.checkouts);
}

#[test]
fn a_checkout_folder_named_deadband_workspace_is_refused() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    assert!(crate::workspaces::folder_name(".deadband-workspace").is_err());
    assert!(Repo::named(&setup.web.clone, ".deadband-workspace").is_err());
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo {
                start: None,
                source: crate::workspaces::RepoSource::Path(setup.web.clone.clone()),
                chosen_by: crate::ChosenBy::Person,
                folder: Some(".deadband-workspace".to_owned()),
            },
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::BadFolder { ref folder, .. } if folder == ".deadband-workspace"),
        "{outcome:?}"
    );
}

#[test]
fn add_writes_the_marker_that_a_workspace_made_before_markers_lacks() {
    let setup = setup();
    let workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let marker = workspace.path.join(".deadband-workspace");
    fs::remove_file(&marker).unwrap();
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
    assert!(marker.is_file());
}

#[test]
fn add_refuses_a_default_folder_that_is_not_a_folder_name() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let infra = fixture_named("_infra");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&infra.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::BadFolder { ref folder, .. } if folder == "_infra"),
        "{outcome:?}"
    );
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::named(&infra.clone, "infra").unwrap(),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
}

#[test]
fn new_refuses_a_default_folder_that_is_not_a_folder_name_only_for_several_repositories() {
    let setup = setup();
    let infra = fixture_named("_infra");
    let repos = [Repo::new(&setup.api.clone), Repo::new(&infra.clone)];
    let outcome = setup
        .workspaces
        .create_repos(&setup.root, &name("triage"), &repos, Mode::Change, None)
        .unwrap();
    assert!(
        matches!(outcome, NewOutcome::BadFolder { index: 1, ref folder, .. } if folder == "_infra"),
        "{outcome:?}"
    );
    created(&setup, "solo", &[Repo::new(&infra.clone)]);
}

#[test]
fn new_checks_a_workspace_manifest_against_the_clones_and_deletes_the_workspace_when_it_fails() {
    let setup = setup();
    let text = "[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"web-missing\"]\n";
    let outcome = setup
        .workspaces
        .create_repos(
            &setup.root,
            &name("triage"),
            &both(&setup),
            Mode::Change,
            Some(&text.into()),
        )
        .unwrap();
    assert!(
        matches!(outcome, NewOutcome::ManifestRefused(_)),
        "{outcome:?}"
    );
    assert!(!setup.root.join("triage").exists());
    assert!(!setup.state.join("triage.json").exists());
}

/// Writes the record of `triage` as an `add` of `web` that stopped after
/// it wrote the record with the unfinished checkout, and returns the
/// checkout's directory.
fn stopped_add(setup: &Setup) -> PathBuf {
    let mut workspace = created(setup, "triage", &[Repo::new(&setup.api.clone)]);
    let mut planned = workspace.checkouts[0].clone();
    planned.name = "web".to_owned();
    planned.source.clone_from(&setup.web.clone);
    planned.path = setup.root.join("triage/web");
    planned.commit = None;
    let url = crate::RepoUrl::from_remote(&setup.web.origin.display().to_string()).unwrap();
    let origin = crate::mirror::Origin::of(url, &setup.web.clone).unwrap();
    let mirrors = setup.state.parent().unwrap().join("mirrors");
    planned.made = Made::clone_of(mirrors.join(origin.key));
    workspace.checkouts.push(planned);
    setup.workspaces.store.update(&mut workspace).unwrap();
    setup.root.join("triage/web")
}

/// Clones `web`'s origin into the unfinished checkout's directory at
/// `path`, as an earlier run would have.
fn cloned_at(setup: &Setup, path: &Path) {
    git(
        &setup.root,
        &[
            "clone",
            "--quiet",
            &setup.web.origin.display().to_string(),
            "triage/web",
        ],
    );
    assert!(path.join(".git").is_dir());
}

/// A workspace manifest that refers to a unit that no file declares, so
/// the merged manifest fails.
const BROKEN: &str = "[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"web-missing\"]\n";

#[test]
fn a_workspace_with_an_unfinished_checkout_names_it() {
    let setup = setup();
    stopped_add(&setup);
    let workspace = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(
        workspace
            .unfinished_checkout()
            .map(|checkout| checkout.name.as_str()),
        Some("web")
    );
    let finished = created(&setup, "other", &[Repo::new(&setup.web.clone)]);
    assert_eq!(finished.unfinished_checkout(), None);
}

#[test]
fn a_resumed_add_that_fails_restores_the_earlier_record_and_deletes_the_partial_clone() {
    let setup = setup();
    let path = stopped_add(&setup);
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            Some(&BROKEN.into()),
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ManifestRefused(_)),
        "{outcome:?}"
    );
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts.len(), 1);
    assert_eq!(read.unfinished_checkout(), None);
    assert!(!path.exists());
}

#[test]
fn a_resumed_add_that_fails_keeps_a_finished_clone_that_holds_work_and_says_so() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    git(&path, &["switch", "--quiet", "-c", "triage"]);
    write(path.join("notes.md"), "draft\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            Some(&BROKEN.into()),
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { ref reason, .. } if reason.contains("merged manifest fails") && reason.contains("notes.md")),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(path.join("notes.md")).unwrap(),
        "draft\n"
    );
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert!(read.unfinished_checkout().is_some());
}

#[test]
fn a_resumed_add_that_fails_deletes_a_finished_clone_without_work_and_restores_the_record() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    git(&path, &["switch", "--quiet", "-c", "triage"]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            Some(&BROKEN.into()),
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ManifestRefused(_)),
        "{outcome:?}"
    );
    assert!(!path.exists());
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts.len(), 1);
}

#[test]
fn the_same_add_refuses_to_delete_a_partial_clone_that_holds_an_ignored_file() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    write(path.join(".git/info/exclude"), ".env\n");
    write(path.join(".env"), "SECRET=local\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { ref reason, .. } if reason.contains("ignored") && reason.contains(".env")),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(path.join(".env")).unwrap(),
        "SECRET=local\n"
    );
}

#[test]
fn the_same_add_refuses_to_delete_a_partial_clone_with_an_edit_that_the_index_hides() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    write(path.join("local.txt"), "committed\n");
    git(&path, &["add", "local.txt"]);
    git(&path, &["commit", "--quiet", "-m", "Local"]);
    git(&path, &["push", "--quiet", "origin", "HEAD"]);
    git(&path, &["update-index", "--skip-worktree", "local.txt"]);
    write(path.join("local.txt"), "edited\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { ref reason, .. } if reason.contains("local.txt is marked skip-worktree")),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(path.join("local.txt")).unwrap(),
        "edited\n"
    );
}

/// Commits a submodule `sub`, whose git directory is its own folder's `.git`, in
/// the checkout at `path`, and pushes the commit. Git's status of the checkout
/// shows nothing then.
fn with_own_submodule(setup: &Setup, path: &Path) -> PathBuf {
    let origin = setup.web.origin.to_str().unwrap();
    git(path, &["clone", "--quiet", origin, "sub"]);
    git(path, &["add", "sub"]);
    git(path, &["commit", "--quiet", "-m", "Add the submodule"]);
    git(path, &["push", "--quiet", "origin", "HEAD"]);
    assert_eq!(git(path, &["status", "--porcelain"]), "");
    path.join("sub")
}

/// Commits on the branch `draft` of the repository at `dir`, and checks out
/// again what was checked out before.
fn commit_on_draft(dir: &Path) {
    git(dir, &["switch", "--quiet", "-c", "draft"]);
    git(dir, &["commit", "--quiet", "--allow-empty", "-m", "Mine"]);
    git(dir, &["switch", "--quiet", "-"]);
}

/// Stashes a new file in the repository at `dir`.
fn stash_in(dir: &Path) {
    write(dir.join("draft.txt"), "mine\n");
    git(dir, &["add", "draft.txt"]);
    git(dir, &["stash", "--quiet"]);
}

/// Moves the git directory of the submodule `sub` of the clone at `path` below
/// `.git/modules`, and deletes everything else but `.git`.
fn only_git_left(path: &Path) {
    let modules = path.join(".git/modules");
    fs::create_dir_all(&modules).unwrap();
    fs::rename(path.join("sub/.git"), modules.join("sub")).unwrap();
    fs::remove_dir_all(path.join("sub")).unwrap();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() != ".git" {
            fs::remove_file(entry.path()).unwrap();
        }
    }
}

/// Runs the same `add` again with `manifest`, and returns why it keeps the
/// clone.
fn kept_by_the_same_add(setup: &Setup, manifest: Option<&str>) -> String {
    let manifest = manifest.map(Into::into);
    let web = Repo::new(&setup.web.clone);
    let outcome = setup
        .workspaces
        .add(&name("triage"), &web, Mode::Change, manifest.as_ref())
        .unwrap();
    let AddOutcome::ResumeBlocked { reason, .. } = outcome else {
        panic!("{outcome:?}");
    };
    reason
}

#[test]
fn the_same_add_refuses_to_delete_a_clone_of_only_git_whose_submodule_holds_a_stash() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    git(&path, &["clone", "--quiet", origin, "sub"]);
    stash_in(&path.join("sub"));
    only_git_left(&path);
    let reason = kept_by_the_same_add(&setup, None);
    assert!(
        reason.contains("the submodule sub, whose files are gone, holds 1 stash entry"),
        "{reason}"
    );
    assert!(path.join(".git/modules/sub").is_dir());
}

#[test]
fn the_same_add_refuses_to_delete_a_clone_of_only_git_whose_submodule_holds_a_commit() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    git(&path, &["clone", "--quiet", origin, "sub"]);
    commit_on_draft(&path.join("sub"));
    only_git_left(&path);
    let reason = kept_by_the_same_add(&setup, None);
    assert!(
        reason.contains("holds 1 commits that origin does not"),
        "{reason}"
    );
    assert!(path.join(".git/modules/sub").is_dir());
}

#[test]
fn the_same_add_refuses_to_delete_a_clone_with_a_commit_in_a_submodule_with_its_own_git_directory()
{
    // The second clone is finished, and the merged manifest fails.
    for finished in [false, true] {
        let setup = setup();
        let path = stopped_add(&setup);
        cloned_at(&setup, &path);
        let sub = with_own_submodule(&setup, &path);
        commit_on_draft(&sub);
        if finished {
            git(&path, &["switch", "--quiet", "-c", "triage"]);
        }
        let reason = kept_by_the_same_add(&setup, finished.then_some(BROKEN));
        assert!(
            reason.contains("cannot tell whether the clone holds work of its own"),
            "{finished}: {reason}"
        );
        git(&sub, &["rev-parse", "--verify", "refs/heads/draft"]);
    }
}

#[test]
fn a_removal_of_an_unfinished_clone_asks_for_leave_for_the_commits_of_its_submodule() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    commit_on_draft(&with_own_submodule(&setup, &path));
    let plan = |discard_changes, delete_unmerged| {
        let allow = Allow {
            discard_changes,
            delete_unmerged,
        };
        setup
            .workspaces
            .plan_removal(&name("triage"), allow)
            .unwrap()
    };
    for force in [false, true] {
        let refused = plan(force, false);
        let RemovalPlan::Unpushed { commits, held, .. } = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(commits, 1);
        assert!(
            held[0].texts()[0].ends_with(" in refs/heads/draft of sub"),
            "{held:?}"
        );
    }
    let refused = plan(false, true);
    let RemovalPlan::Dirty { changes, .. } = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(
        changes,
        [
            r#"web: a submodule that mxv cannot read, because "sub" keeps its git directory in its own folder"#
        ]
    );
    let allowed = plan(true, true);
    assert!(matches!(allowed, RemovalPlan::Ready(_)), "{allowed:?}");
}

#[test]
fn the_same_add_refuses_to_delete_a_clone_with_a_commit_in_a_repository_that_git_does_not_track() {
    // The second clone is finished, and the merged manifest fails.
    for finished in [false, true] {
        let setup = setup();
        let path = stopped_add(&setup);
        cloned_at(&setup, &path);
        let origin = setup.web.origin.to_str().unwrap();
        git(&path, &["clone", "--quiet", origin, "sub"]);
        commit_on_draft(&path.join("sub"));
        if finished {
            git(&path, &["switch", "--quiet", "-c", "triage"]);
        }
        let reason = kept_by_the_same_add(&setup, finished.then_some(BROKEN));
        assert!(
            reason.contains(
                r#"commits that no remote holds in repositories that git does not track: "sub""#
            ),
            "{finished}: {reason}"
        );
        git(
            &path.join("sub"),
            &["rev-parse", "--verify", "refs/heads/draft"],
        );
    }
}

#[test]
fn the_same_add_refuses_to_delete_a_clone_with_an_untracked_repository_that_git_cannot_read() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    git(&path, &["clone", "--quiet", origin, "sub"]);
    write(path.join("sub/draft.txt"), "mine\n");
    fs::rename(path.join("sub/.git/HEAD"), path.join("sub/.git/HEAD.aside")).unwrap();
    let reason = kept_by_the_same_add(&setup, None);
    assert!(reason.contains("mxv cannot tell"), "{reason}");
}

#[test]
fn a_removal_of_an_unfinished_clone_asks_for_leave_for_the_commits_of_an_untracked_repository() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    git(&path, &["clone", "--quiet", origin, "sub"]);
    commit_on_draft(&path.join("sub"));
    let plan = |delete_unmerged| {
        let allow = Allow {
            discard_changes: true,
            delete_unmerged,
        };
        setup
            .workspaces
            .plan_removal(&name("triage"), allow)
            .unwrap()
    };
    let refused = plan(false);
    assert!(
        matches!(refused, RemovalPlan::Unpushed { commits: 1, .. }),
        "{refused:?}"
    );
    let allowed = plan(true);
    assert!(matches!(allowed, RemovalPlan::Ready(_)), "{allowed:?}");
}

#[test]
fn a_clone_that_git_cannot_read_needs_leave_for_a_commit_in_a_repository_inside_it() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    git(&path, &["clone", "--quiet", origin, "sub"]);
    commit_on_draft(&path.join("sub"));
    fs::rename(path.join(".git/HEAD"), path.join(".git/HEAD.aside")).unwrap();
    for (delete_unmerged, ready) in [(false, false), (true, true)] {
        let allow = Allow {
            discard_changes: true,
            delete_unmerged,
        };
        let planned = setup
            .workspaces
            .plan_removal(&name("triage"), allow)
            .unwrap();
        if ready {
            assert!(matches!(planned, RemovalPlan::Ready(_)), "{planned:?}");
        } else {
            assert!(
                matches!(planned, RemovalPlan::Unpushed { commits: 1, .. }),
                "{planned:?}"
            );
        }
    }
}

#[test]
fn a_clone_that_git_cannot_read_needs_leave_for_a_commit_in_its_submodule() {
    let setup = setup();
    let path = stopped_add(&setup);
    cloned_at(&setup, &path);
    let origin = setup.web.origin.to_str().unwrap();
    let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    git(&path, &[&local[..], &["add", origin, "sub"]].concat());
    commit_on_draft(&path.join("sub"));
    fs::rename(path.join(".git/HEAD"), path.join(".git/HEAD.aside")).unwrap();
    let plan = |delete_unmerged| {
        let allow = Allow {
            discard_changes: true,
            delete_unmerged,
        };
        setup
            .workspaces
            .plan_removal(&name("triage"), allow)
            .unwrap()
    };
    let refused = plan(false);
    let RemovalPlan::Unpushed { commits, held, .. } = &refused else {
        panic!("{refused:?}");
    };
    assert_eq!((*commits, held.len()), (1, 1));
    assert_eq!(
        (held[0].path.as_str(), held[0].files),
        ("sub", crate::backend::Files::Present)
    );
    let allowed = plan(true);
    let RemovalPlan::Ready(removal) = &allowed else {
        panic!("{allowed:?}");
    };
    let named = |warning: &String| warning.contains("of the submodule sub");
    assert!(removal.warnings.iter().any(named), "{removal:?}");
}

#[test]
fn a_stash_entry_of_a_submodule_comes_before_the_changes_of_every_checkout() {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    let [api, web] = [0, 1].map(|index| {
        let path = &workspace.checkouts[index].path;
        let sub = with_own_submodule(&setup, path);
        let names = "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n";
        write(path.join(".gitmodules"), names);
        git(path, &["add", ".gitmodules"]);
        git(path, &["commit", "--quiet", "-m", "Name the submodule"]);
        git(path, &["push", "--quiet", "origin", "HEAD"]);
        git(path, &["submodule", "--quiet", "absorbgitdirs"]);
        sub
    });
    for number in 0..12 {
        write(api.join(format!("{number}.txt")), "mine\n");
    }
    stash_in(&api);
    stash_in(&web);
    write(web.join("last.txt"), "mine\n");
    let plan = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap();
    let RemovalPlan::Dirty { changes, .. } = plan else {
        panic!("{plan:?}");
    };
    assert_eq!(
        changes[..2],
        [
            "api: the submodule sub holds 1 stash entry",
            "web: the submodule sub holds 1 stash entry",
        ]
    );
    let hidden = &changes[2..15];
    assert!(
        hidden[..12]
            .iter()
            .all(|item| item.starts_with("api: ?? sub/")),
        "{changes:?}"
    );
    assert_eq!(hidden[12], "web: ?? sub/last.txt");
}

#[test]
fn add_refuses_a_workspace_whose_one_checkout_has_a_folder_that_cannot_be_a_prefix() {
    let setup = setup();
    let infra = fixture_named("_infra");
    created(&setup, "triage", &[Repo::new(&infra.clone)]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ExistingFolderInvalid { ref folder, .. } if folder == "_infra"),
        "{outcome:?}"
    );
    assert!(!setup.root.join("triage/web").exists());
}

#[test]
fn add_accepts_a_workspace_whose_one_checkout_has_a_folder_in_upper_case() {
    let setup = setup();
    let app = fixture_named("MyApp");
    created(&setup, "triage", &[Repo::new(&app.clone)]);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(workspace.checkouts.len(), 2);
    assert_eq!(
        workspace
            .checkouts
            .first()
            .map(|checkout| checkout.name.as_str()),
        Some("MyApp")
    );
}

#[test]
fn the_same_add_resumes_a_checkout_that_a_stopped_add_left_without_a_directory() {
    let setup = setup();
    let path = stopped_add(&setup);
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(workspace.checkouts.len(), 2);
    assert!(workspace.checkouts[1].commit.is_some());
    assert_eq!(branch(&path), "triage");
    let agents = fs::read_to_string(workspace.agents_file()).unwrap();
    assert!(agents.contains("`web/`"), "{agents}");
}

#[test]
fn the_same_add_deletes_a_partial_clone_and_clones_again() {
    let setup = setup();
    let path = stopped_add(&setup);
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
    assert_eq!(branch(&path), "triage");
}

#[test]
fn the_same_add_keeps_a_clone_that_reached_the_workspace_branch_and_records_its_commit() {
    let setup = setup();
    let path = stopped_add(&setup);
    git(
        &setup.root,
        &[
            "clone",
            "--quiet",
            &setup.web.origin.display().to_string(),
            "triage/web",
        ],
    );
    git(&path, &["switch", "--quiet", "-c", "triage"]);
    write(path.join("notes.md"), "draft\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let head = git(&path, &["rev-parse", "HEAD"]);
    assert_eq!(workspace.checkouts[1].commit.as_deref(), Some(head.trim()));
    assert_eq!(
        fs::read_to_string(path.join("notes.md")).unwrap(),
        "draft\n"
    );
}

#[test]
fn the_same_add_refuses_to_delete_a_directory_that_holds_files_outside_a_clone() {
    let setup = setup();
    let path = stopped_add(&setup);
    fs::create_dir_all(&path).unwrap();
    write(path.join("notes.md"), "draft\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { path: ref blocked, .. } if *blocked == path),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(path.join("notes.md")).unwrap(),
        "draft\n"
    );
}

#[test]
fn the_same_add_refuses_to_delete_a_partial_clone_that_holds_a_commit_of_its_own() {
    let setup = setup();
    let path = stopped_add(&setup);
    git(
        &setup.root,
        &[
            "clone",
            "--quiet",
            &setup.web.origin.display().to_string(),
            "triage/web",
        ],
    );
    git(
        &path,
        &["commit", "--quiet", "--allow-empty", "-m", "Local"],
    );
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { ref reason, .. } if reason.contains("1 commits")),
        "{outcome:?}"
    );
    assert!(path.join(".git").is_dir());
}

#[test]
fn the_same_add_refuses_to_delete_a_partial_clone_that_holds_an_untracked_file() {
    let setup = setup();
    let path = stopped_add(&setup);
    git(
        &setup.root,
        &[
            "clone",
            "--quiet",
            &setup.web.origin.display().to_string(),
            "triage/web",
        ],
    );
    write(path.join("notes.md"), "draft\n");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { ref reason, .. } if reason.contains("untracked")),
        "{outcome:?}"
    );
    assert_eq!(
        fs::read_to_string(path.join("notes.md")).unwrap(),
        "draft\n"
    );
}

#[test]
fn another_add_refuses_while_a_checkout_is_unfinished_and_names_it() {
    let setup = setup();
    stopped_add(&setup);
    let other = fixture_named("docs");
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&other.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    let AddOutcome::Incomplete {
        folder, repository, ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(folder, "web");
    assert_eq!(repository, setup.web.clone);
    assert!(!setup.root.join("triage/docs").exists());
}

#[test]
fn a_broken_checkout_manifest_removes_the_workspace_manifests_globs_from_every_checkout() {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    write(
        workspace.manifest_file(),
        "disposable = [\"api/coverage/\"]\n",
    );
    let api = &workspace.checkouts[0];
    let web = &workspace.checkouts[1];
    let (set, warning) = setup.workspaces.disposable_set(&workspace, api);
    assert!(set.matches("coverage/"));
    assert_eq!(warning, None);
    let broken = web.path.join("mxv.toml");
    write(&broken, "ports = [\n");
    let (set, warning) = setup.workspaces.disposable_set(&workspace, api);
    assert!(!set.matches("coverage/"));
    let warning = warning.unwrap();
    assert!(warning.contains(&broken.display().to_string()), "{warning}");
    assert!(warning.contains("another checkout"), "{warning}");
    assert!(!warning.contains("the workspace manifest "), "{warning}");
    let (_, warning) = setup.workspaces.disposable_set(&workspace, web);
    let warning = warning.unwrap();
    assert!(warning.contains("of the checkout \"web\""), "{warning}");
    assert_eq!(warning.matches("is invalid").count(), 1, "{warning}");
}

#[test]
fn removing_a_workspace_of_two_repositories_removes_both_clones() {
    let setup = setup();
    created(&setup, "triage", &both(&setup));
    let RemovalPlan::Ready(removal) = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap()
    else {
        panic!("the removal is refused");
    };
    assert_eq!(removal.checkouts.len(), 2);
    let RemovalOutcome::Done(_) = setup.workspaces.remove(removal).unwrap() else {
        panic!("the workspace changed");
    };
    assert!(!setup.root.join("triage").exists());
    assert!(!setup.state.join("triage.json").exists());
}

#[test]
fn a_removal_refuses_unpushed_work_in_the_second_checkout_and_names_it() {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    let web = workspace.checkouts[1].path.clone();
    git(&web, &["commit", "--quiet", "--allow-empty", "-m", "Local"]);
    let plan = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap();
    let RemovalPlan::Unpushed {
        checkout, commits, ..
    } = plan
    else {
        panic!("{plan:?}");
    };
    assert_eq!(checkout, web);
    assert_eq!(commits, 1);
    assert!(workspace.checkouts[0].path.exists());
}

#[test]
fn a_removal_refuses_a_stash_in_the_second_checkout_and_names_it() {
    let setup = setup();
    let workspace = created(&setup, "triage", &both(&setup));
    let web = workspace.checkouts[1].path.clone();
    write(web.join("notes.md"), "draft\n");
    git(&web, &["stash", "push", "--include-untracked", "--quiet"]);
    let plan = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap();
    assert!(
        matches!(plan, RemovalPlan::Stashed { ref checkout, .. } if *checkout == web),
        "{plan:?}"
    );
}

#[test]
fn a_removal_plans_without_contacting_an_origin_that_is_gone() {
    let setup = setup();
    created(&setup, "triage", &both(&setup));
    fs::remove_dir_all(&setup.web.origin).unwrap();
    let plan = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap();
    assert!(matches!(plan, RemovalPlan::Ready(_)), "{plan:?}");
}

#[test]
fn a_removal_deletes_a_partial_clone_of_an_unfinished_add_without_a_fetch() {
    let setup = setup();
    let path = stopped_add(&setup);
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    let RemovalPlan::Ready(removal) = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap()
    else {
        panic!("the removal is refused");
    };
    let RemovalOutcome::Done(_) = setup.workspaces.remove(removal).unwrap() else {
        panic!("the workspace changed");
    };
    assert!(!setup.root.join("triage").exists());
    assert!(!setup.state.join("triage.json").exists());
}

#[test]
fn a_removal_refuses_a_partial_clone_of_an_unfinished_add_that_holds_files() {
    let setup = setup();
    let path = stopped_add(&setup);
    fs::create_dir_all(path.join(".git/objects")).unwrap();
    write(path.join("notes.txt"), "kept\n");
    let plan = setup
        .workspaces
        .plan_removal(&name("triage"), Allow::default())
        .unwrap();
    let RemovalPlan::Dirty { changes, .. } = plan else {
        panic!("the removal is not refused: {plan:?}");
    };
    assert!(
        changes
            .first()
            .is_some_and(|change| change.starts_with("web: ")),
        "{changes:?}"
    );
    assert!(path.join("notes.txt").exists());
}

#[test]
fn add_on_a_retiring_workspace_keeps_its_state() {
    let setup = setup();
    let mut workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let archive: ArchiveId = "a".repeat(32).try_into().unwrap();
    let retiring = WorkspaceState::retiring(archive);
    setup
        .workspaces
        .store
        .advance(&mut workspace, retiring.clone())
        .unwrap();
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts.len(), 2);
    assert_eq!(read.state(), retiring);
}

#[test]
fn add_beside_an_older_unfinished_archive_without_ids_keeps_the_record_without_an_id_at_version_four()
 {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let path = setup.workspaces.store.path(&name("triage"));
    let mut record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let fields = record.as_object_mut().unwrap();
    fields.remove("id");
    fields.remove("state");
    fields.insert("version".to_owned(), 2.into());
    write(&path, record.to_string());
    let archive = setup
        .state
        .parent()
        .unwrap()
        .join("archives/triage/archive.json");
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    let older = serde_json::json!({
        "version": 2,
        "id": "a".repeat(32),
        "state": "retiring",
        "time": 0,
        "name": "triage",
        "kind": "clone",
        "path": setup.root.join("triage"),
        "checkouts": [],
    });
    write(&archive, older.to_string());
    let outcome = setup
        .workspaces
        .add(
            &name("triage"),
            &Repo::new(&setup.web.clone),
            Mode::Change,
            None,
        )
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
    let read = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(read.checkouts.len(), 2);
    assert_eq!(read.id, None);
    assert_eq!(read.version, MULTI_CHECKOUT_RECORD_VERSION);
}
