//! The tests of when a creation contacts an origin. The backend leaves a
//! file beside the mirror at each contact, and a test waits for such a file
//! in place of a fixed time.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read and write the files beside the mirrors that they made"
)]

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tempfile::TempDir;

use crate::clock;
use crate::error::Error;
use crate::record::Workspace;
use crate::store::Store;
use crate::testing::{Fixture, advance_origin, fixture, git, push_branch};
use crate::workspaces::tests::Scripted;
use crate::workspaces::{Mode, NewOutcome, Repo, RepoSource, Workspaces};

/// A fixture repository, and the directory of the workspaces and mirrors.
struct Setup {
    fixture: Fixture,
    base: PathBuf,
    _dir: TempDir,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    Setup {
        fixture: fixture(),
        base: dir.path().canonicalize().unwrap(),
        _dir: dir,
    }
}

impl Setup {
    /// Returns the workspaces, which run git through `backend`.
    fn workspaces(&self, backend: Scripted) -> Workspaces<Scripted> {
        Workspaces::new(Store::new(self.base.join("state")), backend)
            .with_mirrors(self.base.join("mirrors"))
    }

    /// Returns the repository by the URL of its origin.
    fn by_url(&self) -> Repo {
        let url = format!("file://{}", self.fixture.origin.display());
        Repo::of(
            RepoSource::from_argument(url).unwrap(),
            crate::ChosenBy::Person,
        )
    }

    /// Creates the workspace `name` of `repo`.
    fn create(&self, backend: Scripted, name: &str, repo: &Repo) -> Result<Workspace, Error> {
        let outcome = self.workspaces(backend).create_repos(
            &self.base.join("mxv"),
            &name.parse().unwrap(),
            std::slice::from_ref(repo),
            Mode::Change,
            None,
        )?;
        let NewOutcome::Created(workspace) = outcome else {
            panic!("{outcome:?}");
        };
        Ok(workspace)
    }
}

/// Returns the file beside `mirror` that holds one byte for each contact of
/// the kind `kind`.
fn notes(mirror: &Path, kind: &str) -> PathBuf {
    mirror.with_extension(kind)
}

/// Notes a contact of the kind `kind` with the origin of `mirror`.
fn note(mirror: &Path, kind: &str) {
    let path = notes(mirror, kind);
    let mut file = fs::File::options()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(b".").unwrap();
}

/// Returns how many contacts of the kind `kind` were noted.
fn noted(mirror: &Path, kind: &str) -> usize {
    fs::read(notes(mirror, kind)).map_or(0, |notes| notes.len())
}

/// Waits until a contact of the kind `kind` was noted.
fn wait_for(mirror: &Path, kind: &str) {
    let deadline = clock::deadline_in(Duration::from_secs(10));
    while noted(mirror, kind) == 0 {
        assert!(clock::now() < deadline, "no {kind} began");
        clock::pause(Duration::from_millis(5));
    }
}

/// Returns a backend that notes each fetch and each listing.
fn noting() -> Scripted {
    let mut backend = Scripted::plain();
    backend.before_mirror_fetch = |mirror| {
        note(mirror, "fetches");
        None
    };
    backend.before_listing = |mirror| note(mirror, "listings");
    backend
}

fn mirror_of(workspace: &Workspace) -> PathBuf {
    workspace.checkouts[0].mirror().unwrap().to_path_buf()
}

#[test]
fn an_origin_names_its_default_branch_while_its_mirror_is_fetched() {
    let setup = setup();
    setup
        .create(Scripted::plain(), "first", &setup.by_url())
        .unwrap();
    let mut backend = noting();
    backend.before_mirror_fetch = |mirror| {
        note(mirror, "fetches");
        wait_for(mirror, "listings");
        None
    };
    backend.before_listing = |mirror| {
        note(mirror, "listings");
        wait_for(mirror, "fetches");
    };
    let tip = advance_origin(&setup.fixture);
    let second = setup.create(backend, "second", &setup.by_url()).unwrap();
    assert_eq!(second.checkouts[0].commit, Some(tip));
    assert_eq!(noted(&mirror_of(&second), "fetches"), 1);
}

#[test]
fn when_the_question_and_the_fetch_both_fail_the_question_is_reported() {
    let setup = setup();
    setup
        .create(Scripted::plain(), "first", &setup.by_url())
        .unwrap();
    fs::remove_dir_all(&setup.fixture.origin).unwrap();
    let mut backend = noting();
    backend.before_mirror_fetch = |mirror| {
        note(mirror, "fetches");
        Some(Error::TimedOut {
            operation: "fetch mirror",
            dir: mirror.to_path_buf(),
            deadline: Duration::ZERO,
        })
    };
    backend.before_listing = |mirror| wait_for(mirror, "fetches");
    let error = setup
        .create(backend, "second", &setup.by_url())
        .unwrap_err();
    assert!(
        matches!(error, Error::MirrorFetchFailed { .. }),
        "{error:?}"
    );
    assert!(!setup.base.join("mxv/second").exists());
}

#[test]
fn an_origin_that_renamed_its_default_branch_starts_the_workspace_on_the_new_one() {
    let setup = setup();
    setup
        .create(Scripted::plain(), "first", &setup.by_url())
        .unwrap();
    let origin = &setup.fixture.origin;
    let tip = push_branch(&setup.fixture, "trunk");
    git(origin, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    git(origin, &["update-ref", "-d", "refs/heads/main"]);
    let second = setup.create(noting(), "second", &setup.by_url()).unwrap();
    assert_eq!(second.checkouts[0].base, "refs/remotes/origin/trunk");
    assert_eq!(second.checkouts[0].commit, Some(tip));
}
