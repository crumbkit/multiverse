//! The tests of the committed table that `mxv new --from` reads: which commit
//! it comes from, and what a dry run asks of the origins that it lists.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::{CommittedFile, CommittedRepos};
use crate::address::ChosenBy;
use crate::backend::Backend as _;
use crate::git::Git;
use crate::manifest::ManifestProblem;
use crate::mirror::RepoOrigin;
use crate::store::Store;
use crate::testing::{Fixture, fixture, git, write};
use crate::workspaces::{Mode, NewOutcome, Repo, RepoSource, Workspaces};

/// An origin that no network resolves.
const LISTED: &str = "listed.example.invalid/acme/auth";

struct Setup {
    fixture: Fixture,
    base: PathBuf,
    workspaces: Workspaces<Git>,
    _dir: TempDir,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    Setup {
        fixture: fixture(),
        workspaces: Workspaces::new(Store::new(base.join("state")), Git)
            .with_mirrors(base.join("mirrors")),
        base,
        _dir: dir,
    }
}

impl Setup {
    /// Commits `text` as the `mxv.toml` of `branch` of the origin through a
    /// second clone, and returns the commit.
    fn commit(&self, branch: &str, text: &str) -> String {
        let root = self.fixture.dir.path().canonicalize().unwrap();
        let other = root.join("other");
        if !other.exists() {
            git(&root, &["clone", "--quiet", "origin.git", "other"]);
        }
        write(other.join("mxv.toml"), text);
        git(&other, &["add", "mxv.toml"]);
        git(&other, &["commit", "--quiet", "-m", "Change the table"]);
        let target = format!("HEAD:refs/heads/{branch}");
        git(&other, &["push", "--quiet", "origin", &target]);
        git(&other, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// Returns the fixture's repository by its path and by the URL of its
    /// origin, each with the name that the result gives the origin.
    fn both(&self) -> [(Repo, String); 2] {
        let origin = git(&self.fixture.clone, &["remote", "get-url", "origin"]);
        let url = format!("file://{}", self.fixture.origin.display());
        let named = Repo::of(RepoSource::from_argument(&url).unwrap(), ChosenBy::Person);
        [
            (Repo::new(&self.fixture.clone), origin.trim().to_owned()),
            (named, url),
        ]
    }

    fn read(&self, repo: &Repo) -> CommittedRepos {
        self.workspaces.committed_repos(repo).unwrap()
    }
}

fn table(entries: &[&str]) -> String {
    format!("[workspace]\nrepos = {entries:?}\n")
}

/// Returns the listed origins of `read` as text, with the file.
fn listed(read: CommittedRepos) -> (CommittedFile, Vec<String>) {
    let CommittedRepos::Listed { file, origins } = read else {
        panic!("{read:?}");
    };
    (file, origins.iter().map(ToString::to_string).collect())
}

#[test]
fn the_table_comes_from_the_origins_default_branch_with_its_commit() {
    let setup = setup();
    let commit = setup.commit("main", &table(&[LISTED]));
    for (repo, origin) in setup.both() {
        let (file, origins) = listed(setup.read(&repo));
        assert_eq!(origins, [LISTED]);
        assert_eq!(file.to_string(), format!("{origin}@{commit}:mxv.toml"));
    }
}

/// The person's checkout holds an edited table and a commit that nobody
/// pushed, and the origin holds a table on a branch that is not its default
/// one.
#[test]
fn a_table_that_is_not_on_the_origins_default_branch_is_not_read() {
    let setup = setup();
    let main = setup.commit("main", "version = 1\n");
    setup.commit("topic", &table(&[LISTED]));
    let clone = &setup.fixture.clone;
    write(clone.join("mxv.toml"), table(&[LISTED]));
    git(clone, &["add", "mxv.toml"]);
    git(clone, &["commit", "--quiet", "-m", "Not pushed"]);
    write(
        clone.join("mxv.toml"),
        table(&["edited.example.invalid/a/b"]),
    );
    for (repo, origin) in setup.both() {
        let read = setup.read(&repo);
        let CommittedRepos::NoTable(file) = read else {
            panic!("{read:?}");
        };
        assert_eq!((file.origin, file.commit), (origin, main.clone()));
    }
}

#[test]
fn a_later_push_is_read_although_the_mirror_exists() {
    let setup = setup();
    let [(repo, _), _] = setup.both();
    setup.commit("main", &table(&[LISTED]));
    listed(setup.read(&repo));
    let commit = setup.commit("main", &table(&["later.example.invalid/acme/web"]));
    let (file, origins) = listed(setup.read(&repo));
    assert_eq!(origins, ["later.example.invalid/acme/web"]);
    assert_eq!(file.commit, commit);
}

#[test]
fn no_file_and_an_empty_list_are_told_apart() {
    let setup = setup();
    let [(repo, _), _] = setup.both();
    let read = setup.read(&repo);
    assert!(matches!(read, CommittedRepos::NoTable(_)), "{read:?}");
    setup.commit("main", &table(&[]));
    let read = setup.read(&repo);
    assert!(matches!(read, CommittedRepos::Empty(_)), "{read:?}");
}

#[test]
fn a_refused_table_names_the_commit_and_the_line() {
    let setup = setup();
    let commit = setup.commit("main", &format!("version = 1\n{}", table(&["../hidden"])));
    for (repo, origin) in setup.both() {
        let read = setup.read(&repo);
        let CommittedRepos::Refused(error) = read else {
            panic!("{read:?}");
        };
        let path = format!("{origin}@{commit}:mxv.toml");
        assert_eq!(error.path, Path::new(&path));
        assert_eq!(error.line, Some(3));
        assert!(matches!(error.problem, ManifestProblem::Invalid { .. }));
        assert!(!error.to_string().contains("hidden"), "{error}");
    }
}

#[test]
fn a_file_of_a_mirror_is_read_only_by_the_full_id_of_a_commit() {
    let setup = setup();
    let commit = setup.commit("main", "version = 1\n");
    let read = |revision: &str| {
        Git.mirror_file_at(&setup.fixture.origin, revision, "mxv.toml")
            .unwrap()
    };
    assert_eq!(read(&commit).as_deref(), Some("version = 1\n"));
    for revision in ["main", "HEAD", "refs/heads/main", "--batch", &commit[..12]] {
        assert_eq!(read(revision), None, "{revision}");
    }
}

/// A dry run that asked the listed origin for its default branch would fail,
/// because no network resolves its host.
#[test]
fn a_dry_run_plans_a_listed_origin_without_asking_it_and_asks_a_named_one() {
    let setup = setup();
    let origin = RepoOrigin::parse(LISTED).unwrap();
    let plan = |second: Repo| {
        setup.workspaces.create_repos(
            &setup.base.join("mxv"),
            &"triage".parse().unwrap(),
            &[Repo::new(&setup.fixture.clone), second],
            Mode::DryRun,
            None,
        )
    };
    let outcome = plan(Repo::of(
        RepoSource::Origin(origin.clone()),
        ChosenBy::Committed,
    ))
    .unwrap();
    let NewOutcome::Planned(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let bases: Vec<(&str, &str)> = workspace
        .checkouts
        .iter()
        .map(|checkout| (checkout.name.as_str(), checkout.base.as_str()))
        .collect();
    assert_eq!(bases, [("app", "refs/remotes/origin/main"), ("auth", "")]);
    assert!(plan(Repo::of(RepoSource::Origin(origin), ChosenBy::Person)).is_err());
}

/// The origin of the person's repository is a path and the other spelling is
/// its `file://` URL, and both share one mirror.
#[test]
fn reading_the_table_records_only_an_address_that_the_person_chose() {
    let setup = setup();
    setup.commit("main", &table(&[LISTED]));
    let [(by_path, path), (by_url, url)] = setup.both();
    let mirror = RepoOrigin::parse(&url)
        .unwrap()
        .mirror_in(&setup.base.join("mirrors"));
    let recorded = || Git.mirror_origin(&mirror).unwrap();
    let mut committed = by_url.clone();
    committed.chosen_by = ChosenBy::Committed;

    listed(setup.read(&committed));
    assert_eq!(recorded(), None);
    listed(setup.read(&by_url));
    assert_eq!(recorded(), Some(url.clone()));
    listed(setup.read(&by_path));
    assert_eq!(recorded(), Some(path.clone()));
    listed(setup.read(&committed));
    assert_eq!(recorded(), Some(path));
}
