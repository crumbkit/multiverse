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
use crate::git::FETCH_DEADLINE;
use crate::record::Workspace;
use crate::store::Store;
use crate::testing::{Fixture, advance_origin, fixture, git, push_branch};
use crate::workspaces::fetching::LISTING_DEADLINE;
use crate::workspaces::tests::Scripted;
use crate::workspaces::{MIRROR_WAIT, Mode, NewOutcome, Repo, RepoSource, Workspaces};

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
        Workspaces::new(
            Store::new(self.base.join("state")),
            backend,
            self.base.join("mirrors"),
        )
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

/// Returns the failure of a contact for `mirror` that missed its deadline.
fn timed_out(mirror: &Path) -> Error {
    Error::TimedOut {
        operation: "contact",
        dir: mirror.to_path_buf(),
        deadline: Duration::ZERO,
    }
}

fn mirror_of(workspace: &Workspace) -> PathBuf {
    workspace.checkouts[0].mirror.clone()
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
        Some(timed_out(mirror))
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

/// Makes the workspace `first` of `repo`, calls `change` with its mirror, and
/// holds the mirror's lock until a second creation lists the origin's
/// references. Returns the mirror and what the second creation gave.
fn behind_a_held_lock(
    setup: &Setup,
    repo: &Repo,
    change: impl FnOnce(&Path),
) -> (PathBuf, Result<Workspace, Error>) {
    let first = setup.create(Scripted::plain(), "first", repo).unwrap();
    let mirror = mirror_of(&first);
    change(&mirror);
    let second = while_held(setup, &mirror, noting(), repo, || {
        wait_for(&mirror, "listings");
    });
    (mirror, second)
}

/// Holds the lock of `mirror` while a second creation of `repo` runs with
/// `backend`, until `during` returns.
fn while_held(
    setup: &Setup,
    mirror: &Path,
    backend: Scripted,
    repo: &Repo,
    during: impl FnOnce(),
) -> Result<Workspace, Error> {
    let mut lock = mirror.to_path_buf().into_os_string();
    lock.push(".lock");
    let held = crate::store::lock(Path::new(&lock), Duration::ZERO).unwrap();
    std::thread::scope(|scope| {
        let second = scope.spawn(|| setup.create(backend, "second", repo));
        during();
        drop(held);
        second.join().unwrap()
    })
}

#[test]
fn two_creations_that_overlap_fetch_their_mirror_once() {
    let setup = setup();
    let repos = [Repo::new(&setup.fixture.clone), setup.by_url()];
    for (round, repo) in repos.iter().enumerate() {
        let names = [format!("first-{round}"), format!("second-{round}")];
        let made = setup.create(Scripted::plain(), &format!("zero-{round}"), repo);
        let mirror = mirror_of(&made.unwrap());
        for kind in ["fetches", "listings", "waits"] {
            let _ = fs::remove_file(notes(&mirror, kind));
        }
        let tip = advance_origin(&setup.fixture);
        let mut holding = Scripted::plain();
        holding.before_mirror_fetch = |mirror| {
            note(mirror, "fetches");
            wait_for(mirror, "waits");
            None
        };
        let mut waiting = noting();
        waiting.before_listing = |mirror| note(mirror, "waits");
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| setup.create(holding, &names[0], repo));
            wait_for(&mirror, "fetches");
            let second = setup.create(waiting, &names[1], repo);
            (first.join().unwrap().unwrap(), second.unwrap())
        });
        assert_eq!(noted(&mirror, "fetches"), 1);
        assert_eq!(noted(&mirror, "waits"), 1);
        for workspace in [first, second] {
            assert_eq!(workspace.checkouts[0].commit.as_ref(), Some(&tip));
        }
    }
}

#[test]
fn a_waiting_creation_fetches_a_commit_that_the_last_fetch_lacks() {
    for by_url in [false, true] {
        let setup = setup();
        let repo = if by_url {
            setup.by_url()
        } else {
            Repo::new(&setup.fixture.clone)
        };
        let mut tip = String::new();
        let (mirror, second) =
            behind_a_held_lock(&setup, &repo, |_| tip = advance_origin(&setup.fixture));
        assert_eq!(second.unwrap().checkouts[0].commit, Some(tip));
        assert_eq!(noted(&mirror, "fetches"), 1);
    }
}

#[test]
fn a_waiting_creation_fetches_nothing_when_the_mirror_equals_the_origin() {
    let setup = setup();
    git(
        &setup.fixture.origin,
        &["tag", "-a", "-m", "One", "v1", "main"],
    );
    let (mirror, second) = behind_a_held_lock(&setup, &setup.by_url(), |_| {});
    assert!(second.unwrap().checkouts[0].commit.is_some());
    assert_eq!(noted(&mirror, "fetches"), 0);
}

/// Checks that a waiting creation fetches the mirror after `change`.
fn fetches_after(change: impl FnOnce(&Setup, &Path)) -> (Setup, PathBuf) {
    let setup = setup();
    let repo = Repo::new(&setup.fixture.clone);
    let (mirror, second) = behind_a_held_lock(&setup, &repo, |mirror| change(&setup, mirror));
    second.unwrap();
    assert_eq!(noted(&mirror, "fetches"), 1);
    (setup, mirror)
}

#[test]
fn a_waiting_creation_fetches_a_tag_that_the_mirror_lacks() {
    let (_setup, mirror) = fetches_after(|setup, _| {
        git(&setup.fixture.origin, &["tag", "v1", "main"]);
    });
    git(&mirror, &["rev-parse", "--verify", "refs/tags/v1"]);
}

#[test]
fn a_waiting_creation_fetches_a_mirror_that_kept_a_branch_the_origin_lost() {
    let (_setup, mirror) = fetches_after(|_, mirror| {
        git(mirror, &["update-ref", "refs/heads/gone", "main"]);
    });
    assert!(git(&mirror, &["for-each-ref", "refs/heads/gone"]).is_empty());
}

#[test]
fn a_waiting_creation_fetches_a_mirror_whose_head_names_another_branch() {
    let (_setup, mirror) = fetches_after(|setup, mirror| {
        push_branch(&setup.fixture, "develop");
        let origin = setup.fixture.origin.display().to_string();
        git(mirror, &["fetch", "--quiet", &origin, "develop:develop"]);
        git(mirror, &["symbolic-ref", "HEAD", "refs/heads/develop"]);
    });
    assert_eq!(
        git(&mirror, &["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/main"
    );
}

#[test]
fn a_waiting_creation_fetches_a_mirror_that_records_another_address() {
    let (setup, mirror) = fetches_after(|_, mirror| {
        git(
            mirror,
            &["config", "mxv.origin", "ssh://git@example.invalid/app"],
        );
    });
    assert_eq!(
        git(&mirror, &["config", "mxv.origin"]).trim(),
        setup.fixture.origin.display().to_string()
    );
}

#[test]
fn a_waiting_creation_that_cannot_read_the_origin_fails_and_leaves_nothing() {
    for by_url in [false, true] {
        let setup = setup();
        let repo = if by_url {
            setup.by_url()
        } else {
            Repo::new(&setup.fixture.clone)
        };
        let (_, second) = behind_a_held_lock(&setup, &repo, |_| {
            fs::remove_dir_all(&setup.fixture.origin).unwrap();
        });
        let error = second.unwrap_err();
        assert!(
            matches!(error, Error::MirrorFetchFailed { .. }),
            "{error:?}"
        );
        assert!(!setup.base.join("mxv/second").exists());
    }
}

#[test]
fn a_waiting_creation_fetches_a_mirror_without_the_time_of_a_fetch() {
    let (_setup, mirror) = fetches_after(|_, mirror| {
        fs::remove_file(mirror.join("FETCH_HEAD")).unwrap();
    });
    assert!(mirror.join("FETCH_HEAD").is_file());
}

#[test]
fn a_waiting_creation_whose_listing_stalls_fetches_the_mirror() {
    assert!(LISTING_DEADLINE + FETCH_DEADLINE < MIRROR_WAIT);
    for by_url in [false, true] {
        let setup = setup();
        let repo = if by_url {
            setup.by_url()
        } else {
            Repo::new(&setup.fixture.clone)
        };
        let first = setup.create(Scripted::plain(), "first", &repo).unwrap();
        let mirror = mirror_of(&first);
        let mut backend = noting();
        // Only the listing during the wait has the short deadline.
        backend.after_listing =
            |mirror, within| (within == LISTING_DEADLINE).then(|| timed_out(mirror));
        let second = while_held(&setup, &mirror, backend, &repo, || {
            wait_for(&mirror, "listings");
        });
        assert!(second.unwrap().checkouts[0].commit.is_some());
        assert_eq!(noted(&mirror, "fetches"), 1);
    }
}

#[test]
fn a_default_branch_that_changes_after_the_listing_of_a_waiting_creation_is_the_one_used() {
    // The origin's `HEAD` names `main` during the listing, or no branch.
    for during in ["refs/heads/main", "refs/heads/none"] {
        let setup = setup();
        let repo = setup.by_url();
        let first = setup.create(Scripted::plain(), "first", &repo).unwrap();
        let mirror = mirror_of(&first);
        let tip = push_branch(&setup.fixture, "trunk");
        let origin = &setup.fixture.origin;
        git(origin, &["symbolic-ref", "HEAD", during]);
        let mut backend = noting();
        backend.after_listing = |mirror, _| {
            note(mirror, "listed");
            None
        };
        let second = while_held(&setup, &mirror, backend, &repo, || {
            wait_for(&mirror, "listed");
            git(origin, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
            git(origin, &["update-ref", "-d", "refs/heads/main"]);
        })
        .unwrap();
        assert_eq!(second.checkouts[0].base, "refs/remotes/origin/trunk");
        assert_eq!(second.checkouts[0].commit.as_ref(), Some(&tip));
    }
}

#[test]
fn a_waiting_creation_fetches_a_mirror_that_the_other_fetch_left_half_done() {
    let setup = setup();
    let repo = Repo::new(&setup.fixture.clone);
    let zero = setup.create(Scripted::plain(), "zero", &repo).unwrap();
    let mirror = mirror_of(&zero);
    push_branch(&setup.fixture, "develop");
    let tip = advance_origin(&setup.fixture);
    let mut failing = Scripted::plain();
    failing.before_mirror_fetch = |mirror| {
        note(mirror, "begun");
        wait_for(mirror, "listings");
        // The fetch brings one of the two branches before it fails.
        let origin = git(mirror, &["config", "mxv.origin"]);
        git(
            mirror,
            &["fetch", "--quiet", origin.trim(), "develop:develop"],
        );
        Some(timed_out(mirror))
    };
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| setup.create(failing, "first", &repo));
        wait_for(&mirror, "begun");
        let second = setup.create(noting(), "second", &repo);
        (first.join().unwrap(), second.unwrap())
    });
    assert!(matches!(first, Err(Error::TimedOut { .. })), "{first:?}");
    assert_eq!(noted(&mirror, "fetches"), 1);
    assert_eq!(second.checkouts[0].commit, Some(tip));
}
