//! The tests of the address that each fetch of a mirror uses and records.
//! An origin on this machine has two spellings with one mirror: its path and
//! its `file://` URL.

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::address::{Address, ChosenBy};
use crate::backend::Backend as _;
use crate::error::Error;
use crate::git::Git;
use crate::mirror::RepoOrigin;
use crate::name::WorkspaceName;
use crate::needs::follow::Fetched;
use crate::record::Workspace;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::store::Store;
use crate::testing::{Fixture, fixture, git, open_pull_request, push_branch};
use crate::workspaces::{Mode, NewOutcome, Repo, RepoSource, Start, Workspaces};

struct Setup {
    fixture: Fixture,
    root: PathBuf,
    _state: TempDir,
    workspaces: Workspaces<Git>,
}

impl Setup {
    fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        let base = state.path().canonicalize().unwrap();
        Self {
            fixture: fixture(),
            root: base.join("mxv"),
            workspaces: Workspaces::new(Store::new(base.join("state")), Git)
                .with_mirrors(base.join("mirrors")),
            _state: state,
        }
    }

    /// Returns the origin by its path, as the person's repository spells it.
    fn path(&self) -> String {
        self.fixture.origin.display().to_string()
    }

    /// Returns the origin by its `file://` URL.
    fn url(&self) -> String {
        format!("file://{}", self.path())
    }

    fn origin(&self) -> RepoOrigin {
        RepoOrigin::parse(&self.url()).unwrap()
    }

    fn create(&self, name: &str, source: RepoSource, chosen_by: ChosenBy) -> Workspace {
        self.create_of(name, Repo::of(source, chosen_by))
    }

    fn create_of(&self, name: &str, repo: Repo) -> Workspace {
        created(&self.workspaces, &self.root, name, repo)
    }

    /// Creates the workspace `name` of the person's own repository, whose
    /// origin is [`Setup::path`].
    fn create_of_the_persons(&self, name: &str) -> Workspace {
        self.create(
            name,
            RepoSource::Path(self.fixture.clone.clone()),
            ChosenBy::Person,
        )
    }

    fn mirror(&self) -> PathBuf {
        self.origin()
            .mirror_in(&self.root.with_file_name("mirrors"))
    }

    fn recorded(&self) -> Option<String> {
        Git.mirror_origin(&self.mirror()).unwrap()
    }

    /// Removes the address that the mirror records.
    fn forget_recorded(&self) {
        git(&self.mirror(), &["config", "--unset", "mxv.origin"]);
    }
}

/// Creates the workspace `name` of `repo` below `root`.
fn created(workspaces: &Workspaces<Git>, root: &Path, name: &str, repo: Repo) -> Workspace {
    let name: WorkspaceName = name.parse().unwrap();
    let outcome = workspaces
        .create_repos(root, &name, &[repo], Mode::Change, None)
        .unwrap();
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

/// Returns the origin of the first checkout of `workspace`.
fn origin_of(workspace: &Workspace) -> String {
    let checkout = &workspace.checkouts[0].path;
    git(checkout, &["config", "--get", "remote.origin.url"])
        .trim()
        .to_owned()
}

#[test]
fn a_url_and_a_repository_that_the_person_names_each_set_the_recorded_address() {
    let setup = Setup::new();
    setup.create_of_the_persons("one");
    assert_eq!(setup.recorded(), Some(setup.path()));

    let two = setup.create("two", RepoSource::Origin(setup.origin()), ChosenBy::Person);
    assert_eq!(setup.recorded(), Some(setup.url()));
    assert_eq!(origin_of(&two), setup.url());

    let three = setup.create_of_the_persons("three");
    assert_eq!(setup.recorded(), Some(setup.path()));
    assert_eq!(origin_of(&three), setup.path());
}

#[test]
fn an_origin_of_a_committed_file_is_fetched_from_the_recorded_address() {
    let setup = Setup::new();
    setup.create_of_the_persons("one");

    let two = setup.create(
        "two",
        RepoSource::Origin(setup.origin()),
        ChosenBy::Committed,
    );

    assert_eq!(origin_of(&two), setup.path());
    assert_eq!(setup.recorded(), Some(setup.path()));
}

#[test]
fn an_origin_of_a_committed_file_without_a_recorded_address_is_fetched_as_spelled() {
    let setup = Setup::new();

    let one = setup.create(
        "one",
        RepoSource::Origin(setup.origin()),
        ChosenBy::Committed,
    );

    assert_eq!(origin_of(&one), setup.url());
    assert_eq!(setup.recorded(), None);
}

#[test]
fn a_repository_that_a_committed_file_names_leaves_the_recorded_address() {
    let setup = Setup::new();
    let source = || RepoSource::Path(setup.fixture.clone.clone());

    setup.create("one", source(), ChosenBy::Committed);
    assert_eq!(setup.recorded(), None);

    setup.create("two", RepoSource::Origin(setup.origin()), ChosenBy::Person);
    let three = setup.create("three", source(), ChosenBy::Committed);
    assert_eq!(origin_of(&three), setup.url());
    assert_eq!(setup.recorded(), Some(setup.url()));
}

#[test]
fn reading_the_needs_of_a_provider_leaves_the_recorded_address() {
    let setup = Setup::new();
    let read = || setup.workspaces.provider_needs(&setup.origin()).unwrap();

    assert_eq!(read(), Fetched::NoManifest);
    assert_eq!(setup.recorded(), None);

    setup.create_of_the_persons("one");
    assert_eq!(read(), Fetched::NoManifest);
    assert_eq!(setup.recorded(), Some(setup.path()));
}

#[test]
fn a_checkout_of_a_workspace_named_by_its_path_leaves_the_recorded_address() {
    let setup = Setup::new();
    let one = setup.create_of_the_persons("one");
    let checkout = one.checkouts[0].path.clone();
    git(&checkout, &["remote", "set-url", "origin", &setup.url()]);
    let worktree = setup.root.join("beside");
    let beside = worktree.to_str().unwrap();
    git(
        &checkout,
        &["worktree", "add", "--quiet", "--detach", beside],
    );

    let two = setup.create("two", RepoSource::Path(checkout.clone()), ChosenBy::Person);
    assert_eq!(origin_of(&two), setup.path());
    assert_eq!(setup.recorded(), Some(setup.path()));
    setup.create("three", RepoSource::Path(worktree), ChosenBy::Person);
    assert_eq!(setup.recorded(), Some(setup.path()));

    setup.forget_recorded();
    let four = setup.create("four", RepoSource::Path(checkout), ChosenBy::Person);
    assert_eq!(origin_of(&four), setup.url());
    assert_eq!(setup.recorded(), None);
}

/// Adds the origin of `setup` as the submodule `vendor` of the checkout at
/// `holder`, and returns the submodule's directory.
fn submodule(setup: &Setup, holder: &Path) -> PathBuf {
    let url = setup.url();
    let words = ["submodule", "--quiet", "add", &url, "vendor"];
    let allowed = ["-c", "protocol.file.allow=always"];
    git(holder, &[&allowed[..], &words].concat());
    holder.join("vendor")
}

#[test]
fn a_submodule_named_by_its_path_leaves_the_recorded_address() {
    let holder = fixture();
    let root = holder.dir.path().canonicalize().unwrap();
    git(&root, &["clone", "--quiet", "--bare", "origin.git", "bare"]);
    git(
        &root.join("bare"),
        &["worktree", "add", "--quiet", "../beside"],
    );
    let separate = ["clone", "--quiet", "--separate-git-dir", "git-dir"];
    git(&root, &[&separate[..], &["origin.git", "apart"]].concat());

    for checkout in ["app", "beside", "apart"] {
        let setup = Setup::new();
        let vendor = submodule(&setup, &root.join(checkout));
        let worktree = root.join(format!("{checkout}-vendor"));
        git(
            &vendor,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                worktree.to_str().unwrap(),
            ],
        );
        for (name, path) in [("one", vendor), ("two", worktree)] {
            let made = setup.create(name, RepoSource::Path(path), ChosenBy::Person);
            assert_eq!(origin_of(&made), setup.url(), "{checkout} {name}");
            assert_eq!(setup.recorded(), None, "{checkout} {name}");
        }
    }
}

#[test]
fn a_repository_below_a_folder_named_modules_is_the_persons_own() {
    let setup = Setup::new();
    let modules = setup.root.with_file_name("modules");
    std::fs::create_dir(&modules).unwrap();
    git(&modules, &["clone", "--quiet", &setup.path(), "app"]);

    setup.create(
        "one",
        RepoSource::Path(modules.join("app")),
        ChosenBy::Person,
    );

    assert_eq!(setup.recorded(), Some(setup.path()));
}

#[test]
fn a_checkout_is_known_through_a_link_to_the_mirrors_and_after_they_are_gone() {
    let setup = Setup::new();
    let base = setup.root.parent().unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(base, &link).unwrap();
    let through_link =
        Workspaces::new(Store::new(base.join("state")), Git).with_mirrors(link.join("mirrors"));
    let one = setup.create_of_the_persons("one");
    let checkout = one.checkouts[0].path.clone();
    git(&checkout, &["remote", "set-url", "origin", &setup.url()]);
    let repo = || Repo::new(&checkout);

    created(&through_link, &setup.root, "two", repo());
    assert_eq!(setup.recorded(), Some(setup.path()));

    std::fs::remove_dir_all(base.join("mirrors")).unwrap();
    created(&through_link, &setup.root, "three", repo());
    assert_eq!(setup.recorded(), None);

    // The link names the lender, and the mirrors are named without it.
    let four = created(&through_link, &setup.root, "four", repo());
    std::fs::remove_dir_all(base.join("mirrors")).unwrap();
    setup.create_of("five", Repo::new(&four.checkouts[0].path));
    assert_eq!(setup.recorded(), None);
}

#[test]
fn a_start_on_a_branch_or_a_pull_request_follows_the_recorded_address() {
    let starts = [
        Start::Branch("login".parse().unwrap()),
        Start::PullRequest(NonZeroU64::new(7).unwrap()),
    ];
    for (index, start) in starts.into_iter().enumerate() {
        let setup = Setup::new();
        let commit = push_branch(&setup.fixture, "login");
        open_pull_request(&setup.fixture, 7, &commit);
        let committed = Repo::of(RepoSource::Origin(setup.origin()), ChosenBy::Committed)
            .starting_on(start.clone());

        let one = setup.create_of("one", committed.clone());
        assert_eq!(origin_of(&one), setup.url(), "{index}");
        assert_eq!(setup.recorded(), None, "{index}");
        let checkout = one.checkouts[0].path.clone();
        let of_checkout = || Repo::new(&checkout).starting_on(start.clone());
        setup.create_of("two", of_checkout());
        assert_eq!(setup.recorded(), None, "{index}");

        setup.create_of_the_persons("three");
        for (name, repo) in [("four", committed), ("five", of_checkout())] {
            let made = setup.create_of(name, repo);
            assert_eq!(made.checkouts[0].branch, "login", "{index} {name}");
            assert_eq!(origin_of(&made), setup.path(), "{index} {name}");
            assert_eq!(setup.recorded(), Some(setup.path()), "{index} {name}");
        }
    }
}

/// An address with an SSH user other than `git`.
const OTHER_USER: &str = "ssh://deploy@github.com/acme/app";

#[test]
fn an_origin_of_a_committed_file_that_names_another_ssh_user_needs_a_recorded_address() {
    let setup = Setup::new();
    let origin = RepoOrigin::parse(OTHER_USER).unwrap();
    let mirror = origin.mirror_in(&setup.root.with_file_name("mirrors"));
    let address = |chosen_by| setup.workspaces.address_of(&mirror, &origin, chosen_by);
    let refused = || {
        let error = address(ChosenBy::Committed).unwrap_err();
        assert!(
            matches!(&error, Error::AddressUnknown { origin } if origin == "github.com/acme/app"),
            "{error:?}"
        );
        assert!(!error.to_string().contains("deploy"), "{error}");
    };

    refused();
    let read = setup.workspaces.provider_needs(&origin).unwrap();
    assert_eq!(read, Fetched::AddressUnknown);
    assert!(!mirror.exists());
    let named = address(ChosenBy::Person).unwrap();
    assert_eq!(named.url.for_git(), OTHER_USER);

    std::fs::create_dir_all(&mirror).unwrap();
    git(&mirror, &["init", "--quiet", "--bare"]);
    refused();
    // mxv takes no recorded address that holds a password.
    let password = "https://a:b@github.com/acme/app";
    git(&mirror, &["config", "mxv.origin", password]);
    refused();
    let mine = "ssh://me@github.com/acme/app";
    git(&mirror, &["config", "mxv.origin", mine]);
    let recorded = address(ChosenBy::Committed).unwrap();
    assert_eq!(recorded.url.for_git(), mine);
}

#[test]
fn a_checkout_named_by_its_path_keeps_an_origin_with_another_ssh_user() {
    let setup = Setup::new();
    let one = setup.create_of_the_persons("one");
    setup.forget_recorded();
    let mirrors = setup.root.with_file_name("mirrors");
    let url = GitRemote::from(RepoUrl::parse(OTHER_USER).unwrap());

    let address = setup
        .workspaces
        .address_in(
            (&one.checkouts[0].path, ChosenBy::Person),
            url.clone(),
            &setup.mirror(),
            &mirrors,
        )
        .unwrap();

    let chosen_by = ChosenBy::Committed;
    assert_eq!(address, Address { url, chosen_by });
}

#[test]
fn the_host_of_an_origin_of_a_committed_file_goes_to_git_in_lower_case() {
    let setup = Setup::new();
    let mirrors = setup.root.with_file_name("mirrors");
    for (name, spelled, lower) in [
        (
            "url",
            "ssh://GitHub.COM/Acme/App",
            "ssh://github.com/Acme/App",
        ),
        ("scp", "git@GitHub.com:Acme/App", "git@github.com:Acme/App"),
        (
            "port",
            "https://GitHub.com:8443/Acme/App",
            "https://github.com:8443/Acme/App",
        ),
    ] {
        let origin = RepoOrigin::parse(spelled).unwrap();
        // The first two are one repository, which has one mirror.
        let mirror = origin.mirror_in(&mirrors.join(name));
        let address = |chosen_by| {
            let address = setup.workspaces.address_of(&mirror, &origin, chosen_by);
            address.unwrap().url.for_git().to_owned()
        };
        assert_eq!(address(ChosenBy::Committed), lower);
        assert_eq!(address(ChosenBy::Person), spelled);

        std::fs::create_dir_all(&mirror).unwrap();
        git(&mirror, &["init", "--quiet", "--bare"]);
        git(&mirror, &["config", "mxv.origin", spelled]);
        assert_eq!(address(ChosenBy::Committed), spelled);
    }
}
