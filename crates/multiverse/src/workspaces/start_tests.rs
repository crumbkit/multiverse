//! The tests of clones that start on an existing branch of the origin, or on
//! the branch of a pull request.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::fs;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::backend::{Backend as _, RefHolder};
use crate::branch_name::BranchName;
use crate::error::Error;
use crate::git::Git;
use crate::merged::{PullRequestAnswer, PullRequests, Verdict};
use crate::name::WorkspaceName;
use crate::record::{Checkout, Workspace};
use crate::store::Store;
use crate::testing::{
    Fixture, advance_origin, fixture_named, git, open_pull_request, push_branch, write,
};
use crate::workspaces::repo::Placed;
use crate::workspaces::{
    AddOutcome, Allow, Mode, NewOutcome, RemovalPlan, Repo, RepoSource, Start, StartRefused,
    Workspaces,
};

/// Two fixture repositories, `api` and `web`, and workspaces of clones whose
/// root, store and mirrors live in a temporary directory.
struct Setup {
    api: Fixture,
    web: Fixture,
    base: PathBuf,
    root: PathBuf,
    _dir: TempDir,
    workspaces: Workspaces<Git>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    Setup {
        api: fixture_named("api"),
        web: fixture_named("web"),
        workspaces: Workspaces::new(Store::new(base.join("state")), Git)
            .with_mirrors(base.join("mirrors")),
        root: base.join("mxv"),
        base,
        _dir: dir,
    }
}

fn name(text: &str) -> WorkspaceName {
    text.parse().unwrap()
}

fn branch(text: &str) -> BranchName {
    text.parse().unwrap()
}

fn on(text: &str) -> Start {
    Start::Branch(branch(text))
}

fn pull(number: u64) -> Start {
    Start::PullRequest(NonZeroU64::new(number).unwrap())
}

/// Returns the repository of `fixture` by its URL, as an origin that no
/// repository of the person's holds.
fn origin_of(fixture: &Fixture) -> Repo {
    let url = format!("file://{}", fixture.origin.display());
    Repo::of(
        RepoSource::from_argument(url).unwrap(),
        crate::ChosenBy::Person,
    )
}

fn outcome(setup: &Setup, text: &str, repos: &[Repo], mode: Mode) -> NewOutcome {
    setup
        .workspaces
        .create_repos(&setup.root, &name(text), repos, mode, None)
        .unwrap()
}

fn created(setup: &Setup, text: &str, repos: &[Repo]) -> Workspace {
    let outcome = outcome(setup, text, repos, Mode::Change);
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

fn on_login(setup: &Setup) -> Repo {
    Repo::new(&setup.api.clone).starting_on(on("login"))
}

fn text(dir: &Path, args: &[&str]) -> String {
    git(dir, args).trim().to_owned()
}

fn head_branch(checkout: &Path) -> String {
    text(checkout, &["branch", "--show-current"])
}

fn upstream(checkout: &Path) -> String {
    text(
        checkout,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
}

fn commit(checkout: &Path, file: &str) -> String {
    write(checkout.join(file), "text\n");
    git(checkout, &["add", file]);
    git(checkout, &["commit", "--quiet", "-m", file]);
    text(checkout, &["rev-parse", "HEAD"])
}

fn mirror_head(checkout: &Checkout) -> String {
    text(
        checkout.mirror().unwrap(),
        &["--git-dir=.", "symbolic-ref", "HEAD"],
    )
}

/// Returns why the repository at `index` is refused, in a run and in a dry
/// run, and checks that both leave no record and no directory.
fn refused(setup: &Setup, repos: &[Repo], index: usize) -> StartRefused {
    let mut reasons = Vec::new();
    for mode in [Mode::DryRun, Mode::Change] {
        let NewOutcome::StartRefused(refusal) = outcome(setup, "triage", repos, mode) else {
            panic!("{mode:?} is not refused");
        };
        assert_eq!(refusal.index, index);
        assert!(refusal.origin.to_string().ends_with("origin.git"));
        reasons.push(refusal.reason);
        assert!(!setup.root.join("triage").exists(), "{mode:?}");
        assert_eq!(setup.workspaces.find(&name("triage")).unwrap(), None);
    }
    let last = reasons.pop().unwrap();
    assert_eq!(reasons, std::slice::from_ref(&last), "a dry run differs");
    last
}

#[test]
fn a_clone_starts_at_the_tip_of_the_origins_branch_and_tracks_it() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    let workspace = created(&setup, "triage", &[on_login(&setup)]);
    let checkout = &workspace.checkouts[0];
    assert_eq!(checkout.branch, "login");
    assert_eq!(checkout.base, "refs/remotes/origin/main");
    assert_eq!(checkout.commit.as_deref(), Some(tip.as_str()));
    assert_eq!(head_branch(&checkout.path), "login");
    assert_eq!(upstream(&checkout.path), "origin/login");
    assert_eq!(text(&checkout.path, &["rev-parse", "HEAD"]), tip);
    let found = setup.workspaces.find(&name("triage")).unwrap();
    assert_eq!(found, Some(workspace));
}

#[test]
fn a_plain_push_from_the_clone_updates_the_origins_branch() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let workspace = created(&setup, "triage", &[on_login(&setup)]);
    let checkout = &workspace.checkouts[0].path;
    let tip = commit(checkout, "fix.md");
    git(checkout, &["push", "--quiet"]);
    assert_eq!(
        text(&setup.api.origin, &["rev-parse", "refs/heads/login"]),
        tip
    );
}

#[test]
fn the_mirrors_default_branch_stays_and_a_later_workspace_of_the_origin_starts_there() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let tip = text(&setup.api.origin, &["rev-parse", "login"]);
    open_pull_request(&setup.api, 7, &tip);
    for (name, start) in [("one", on("login")), ("two", pull(7))] {
        let repo = origin_of(&setup.api).starting_on(start);
        let workspace = created(&setup, name, &[repo]);
        assert_eq!(workspace.checkouts[0].branch, "login");
        assert_eq!(workspace.checkouts[0].base, "refs/remotes/origin/main");
        assert_eq!(mirror_head(&workspace.checkouts[0]), "refs/heads/main");
    }
    let main = advance_origin(&setup.api);
    let later = created(&setup, "later", &[origin_of(&setup.api)]);
    assert_eq!(later.checkouts[0].branch, "later");
    assert_eq!(later.checkouts[0].commit.as_deref(), Some(main.as_str()));
}

#[test]
fn a_force_pushed_branch_gives_its_new_tip() {
    let setup = setup();
    push_branch(&setup.api, "login");
    created(&setup, "first", &[on_login(&setup)]);
    git(
        &setup.api.origin,
        &["update-ref", "refs/heads/login", "refs/heads/main"],
    );
    let tip = push_branch(&setup.api, "login");
    let workspace = created(&setup, "second", &[on_login(&setup)]);
    assert_eq!(workspace.checkouts[0].commit.as_deref(), Some(tip.as_str()));
}

#[test]
fn two_workspaces_hold_one_branch_and_the_second_push_waits_for_a_pull() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let first = created(&setup, "first", &[on_login(&setup)]);
    let second = created(&setup, "second", &[on_login(&setup)]);
    let (first, second) = (&first.checkouts[0].path, &second.checkouts[0].path);
    commit(first, "first.md");
    git(first, &["push", "--quiet"]);
    commit(second, "second.md");
    let push = std::panic::catch_unwind(|| git(second, &["push", "--quiet"]));
    assert!(push.is_err(), "the origin took a push that loses a commit");
    git(second, &["pull", "--quiet", "--rebase"]);
    git(second, &["push", "--quiet"]);
    assert_eq!(
        text(&setup.api.origin, &["rev-list", "--count", "main..login"]),
        "3"
    );
}

#[test]
fn a_branch_that_the_origin_lacks_is_refused_and_leaves_nothing() {
    let setup = setup();
    for repo in [Repo::new(&setup.api.clone), origin_of(&setup.api)] {
        let repo = repo.starting_on(on("gone"));
        assert_eq!(
            refused(&setup, &[repo], 0),
            StartRefused::BranchNotFound(branch("gone"))
        );
    }
}

#[test]
fn a_branch_that_only_the_persons_repository_has_is_refused() {
    let setup = setup();
    git(&setup.api.clone, &["branch", "local"]);
    let repo = Repo::new(&setup.api.clone).starting_on(on("local"));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::BranchNotFound(branch("local"))
    );
}

#[test]
fn a_tag_with_the_name_is_not_the_branch() {
    let setup = setup();
    git(&setup.api.origin, &["tag", "v1", "main"]);
    let repo = Repo::new(&setup.api.clone).starting_on(on("v1"));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::BranchNotFound(branch("v1"))
    );
}

#[test]
fn the_default_branch_is_refused() {
    let setup = setup();
    for repo in [Repo::new(&setup.api.clone), origin_of(&setup.api)] {
        let repo = repo.starting_on(on("main"));
        assert_eq!(
            refused(&setup, &[repo], 0),
            StartRefused::DefaultBranch(branch("main"))
        );
    }
}

#[test]
fn a_refusal_of_the_second_repository_leaves_nothing_of_the_first() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let second = Repo::new(&setup.web.clone).starting_on(on("gone"));
    assert_eq!(
        refused(&setup, &[on_login(&setup), second], 1),
        StartRefused::BranchNotFound(branch("gone"))
    );
}

#[test]
fn a_repository_with_a_start_and_one_without_get_their_own_branches() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let repos = [on_login(&setup), Repo::new(&setup.web.clone)];
    let workspace = created(&setup, "triage", &repos);
    let branches: Vec<String> = workspace
        .checkouts
        .iter()
        .map(|checkout| head_branch(&checkout.path))
        .collect();
    assert_eq!(branches, ["login", "triage"]);
    let agents = fs::read_to_string(workspace.agents_file()).unwrap();
    assert!(
        agents.contains("on the branch `login`. Its base is `refs/remotes/origin/main`."),
        "{agents}"
    );
    assert!(
        agents.contains("on the branch `triage`, which started from `refs/remotes/origin/main`."),
        "{agents}"
    );
}

#[test]
fn a_local_branch_of_the_persons_repository_refuses_no_start() {
    let setup = setup();
    push_branch(&setup.api, "login");
    git(&setup.api.clone, &["branch", "login"]);
    git(&setup.api.clone, &["branch", "triage"]);
    let workspace = created(&setup, "triage", &[on_login(&setup)]);
    assert_eq!(head_branch(&workspace.checkouts[0].path), "login");
    git(&setup.web.clone, &["branch", "taken"]);
    let without = outcome(
        &setup,
        "taken",
        &[Repo::new(&setup.web.clone)],
        Mode::Change,
    );
    assert!(
        matches!(without, NewOutcome::BranchTaken { .. }),
        "{without:?}"
    );
}

#[test]
fn a_start_without_mirrors_is_refused() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let workspaces = Workspaces::new(Store::new(setup.base.join("other-state")), Git);
    let outcome = workspaces
        .create_repos(
            &setup.root,
            &name("triage"),
            &[on_login(&setup)],
            Mode::Change,
            None,
        )
        .unwrap();
    let NewOutcome::StartRefused(refusal) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(refusal.reason, StartRefused::NoMirrors);
    assert!(!setup.root.join("triage").exists());
}

#[test]
fn a_dry_run_with_a_start_plans_the_branch_and_fetches_nothing() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    open_pull_request(&setup.api, 7, &tip);
    for repo in [Repo::new(&setup.api.clone), origin_of(&setup.api)] {
        for start in [on("login"), pull(7)] {
            let repos = [repo.clone().starting_on(start)];
            let planned = outcome(&setup, "triage", &repos, Mode::DryRun);
            let NewOutcome::Planned(workspace) = planned else {
                panic!("{planned:?}");
            };
            assert_eq!(workspace.checkouts[0].branch, "login");
            assert_eq!(workspace.checkouts[0].base, "refs/remotes/origin/main");
            assert_eq!(workspace.checkouts[0].commit, None);
        }
    }
    assert!(!setup.base.join("mirrors").exists());
}

#[test]
fn a_pull_request_starts_on_the_one_branch_at_its_head() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    push_branch(&setup.api, "other");
    open_pull_request(&setup.api, 7, &tip);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    let workspace = created(&setup, "triage", &[repo]);
    let checkout = &workspace.checkouts[0];
    assert_eq!(checkout.branch, "login");
    assert_eq!(checkout.commit.as_deref(), Some(tip.as_str()));
    assert_eq!(upstream(&checkout.path), "origin/login");
}

#[test]
fn a_pull_request_that_the_origin_does_not_list_is_refused() {
    let setup = setup();
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::PullRequestNotFound(NonZeroU64::new(7).unwrap())
    );
    assert!(!setup.base.join("mirrors").exists());
}

#[test]
fn a_pull_request_whose_commit_is_on_no_branch_is_refused_and_never_fetched() {
    let setup = setup();
    let fork = push_branch(&setup.api, "fork");
    git(&setup.api.origin, &["update-ref", "-d", "refs/heads/fork"]);
    open_pull_request(&setup.api, 7, &fork);
    for repo in [Repo::new(&setup.api.clone), origin_of(&setup.api)] {
        assert_eq!(
            refused(&setup, &[repo.starting_on(pull(7))], 0),
            StartRefused::NoBranchOfPullRequest(NonZeroU64::new(7).unwrap())
        );
    }
    // Another workspace fetches the mirror, which still lacks the commit.
    let workspace = created(&setup, "later", &[Repo::new(&setup.api.clone)]);
    let mirror = RefHolder::Mirror(workspace.checkouts[0].mirror().unwrap());
    assert_eq!(Git.resolve_commit(mirror, &fork).unwrap(), None);
    assert_eq!(Git.refs_under(mirror, "refs/pull/").unwrap(), []);
}

#[test]
fn the_default_branch_is_never_the_branch_of_a_pull_request() {
    let setup = setup();
    let main = text(&setup.api.origin, &["rev-parse", "main"]);
    open_pull_request(&setup.api, 7, &main);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, std::slice::from_ref(&repo), 0),
        StartRefused::NoBranchOfPullRequest(NonZeroU64::new(7).unwrap())
    );
    git(&setup.api.origin, &["branch", "same", "main"]);
    assert_eq!(
        created(&setup, "triage", &[repo]).checkouts[0].branch,
        "same"
    );
}

/// The person's repository can name an older default branch than the origin
/// has now. A pull request starts on neither of them.
#[test]
fn a_new_default_branch_of_the_origin_is_never_the_branch_of_a_pull_request() {
    let setup = setup();
    let trunk = push_branch(&setup.api, "trunk");
    git(
        &setup.api.origin,
        &["symbolic-ref", "HEAD", "refs/heads/trunk"],
    );
    open_pull_request(&setup.api, 7, &trunk);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::NoBranchOfPullRequest(NonZeroU64::new(7).unwrap())
    );
}

#[test]
fn a_pull_request_with_several_branches_at_its_head_is_refused_and_names_them() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    git(&setup.api.origin, &["branch", "login-2", "login"]);
    open_pull_request(&setup.api, 7, &tip);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::SeveralBranches {
            number: NonZeroU64::new(7).unwrap(),
            branches: vec!["login".to_owned(), "login-2".to_owned()],
        }
    );
}

#[test]
fn a_pull_request_whose_branch_has_a_name_that_mxv_does_not_take_is_refused() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    git(&setup.api.origin, &["update-ref", "refs/heads/`id`", &tip]);
    git(&setup.api.origin, &["update-ref", "-d", "refs/heads/login"]);
    open_pull_request(&setup.api, 7, &tip);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::BranchInvalid {
            branch: "`id`".to_owned(),
            rule: crate::BadBranchName::Character,
        }
    );
}

#[test]
fn a_branch_that_another_fetch_drops_after_the_check_fails_the_clone() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let placed = Placed {
        found: setup.workspaces.found(&on_login(&setup)).unwrap(),
        chosen_by: crate::ChosenBy::Person,
        folder: "api".to_owned(),
        start: Some(on("login")),
    };
    let (mut checkout, fetch) = setup
        .workspaces
        .planned_clone(
            (&name("triage"), &setup.root.join("triage")),
            (0, &placed),
            &setup.base.join("mirrors"),
            Mode::Change,
        )
        .unwrap()
        .unwrap();
    git(&setup.api.origin, &["update-ref", "-d", "refs/heads/login"]);
    let mirror = checkout.mirror().unwrap().to_path_buf();
    Git.fetch_mirror(&mirror, &fetch.address, "main").unwrap();
    fs::create_dir_all(setup.root.join("triage")).unwrap();
    let error = setup
        .workspaces
        .make_clone(&mut checkout, &fetch, &mut 0)
        .unwrap_err();
    assert!(matches!(error, Error::CommandFailed { .. }), "{error:?}");
    assert_eq!(checkout.commit, None);
}

/// On a file system that ignores case, git reads the branch `head` of a
/// clone's origin from the file of its `HEAD`, which names the default branch.
#[test]
fn a_pull_request_whose_branch_is_head_in_any_letter_case_is_refused() {
    let setup = setup();
    let tip = push_branch(&setup.api, "login");
    git(&setup.api.origin, &["branch", "-m", "login", "Head"]);
    open_pull_request(&setup.api, 7, &tip);
    let repo = Repo::new(&setup.api.clone).starting_on(pull(7));
    assert_eq!(
        refused(&setup, &[repo], 0),
        StartRefused::BranchInvalid {
            branch: "Head".to_owned(),
            rule: crate::BadBranchName::Reserved,
        }
    );
}

#[test]
fn a_branch_in_another_letter_case_is_not_the_branch() {
    let setup = setup();
    push_branch(&setup.api, "login");
    for repo in [Repo::new(&setup.api.clone), origin_of(&setup.api)] {
        for text in ["LOGIN", "Main"] {
            let repo = repo.clone().starting_on(on(text));
            assert_eq!(
                refused(&setup, &[repo], 0),
                StartRefused::BranchNotFound(branch(text))
            );
        }
    }
    let before = created(&setup, "triage", &[Repo::new(&setup.web.clone)]);
    for mode in [Mode::DryRun, Mode::Change] {
        let repo = Repo::new(&setup.api.clone).starting_on(on("LOGIN"));
        let outcome = add(&setup, &repo, mode);
        let AddOutcome::StartRefused(refusal) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(
            refusal.reason,
            StartRefused::BranchNotFound(branch("LOGIN"))
        );
    }
    assert_eq!(
        setup.workspaces.find(&name("triage")).unwrap(),
        Some(before)
    );
}

/// Gives the origin of `fixture` the branch `name` at `commit` in the one
/// file that holds many references, where names that differ only in letter
/// case stay apart on every file system.
fn packed_branch(fixture: &Fixture, name: &str, commit: &str) {
    git(&fixture.origin, &["pack-refs", "--all"]);
    let file = fixture.origin.join("packed-refs");
    let held = fs::read_to_string(&file).unwrap();
    // Without the header, git does not take the lines for sorted.
    let mut lines: Vec<&str> = held.lines().filter(|line| !line.starts_with('#')).collect();
    let added = format!("{commit} refs/heads/{name}");
    lines.push(&added);
    write(&file, lines.join("\n") + "\n");
}

/// Returns a setup whose mirror of `api` holds the branch `Fix`, and whose
/// origin has since gained the branch `fix` with another commit, which pull
/// request 8 has at its head. Pull request 7 is at `Fix`.
fn with_a_shared_name() -> Setup {
    let setup = setup();
    let first = push_branch(&setup.api, "Fix");
    let repo = Repo::new(&setup.api.clone).starting_on(on("Fix"));
    created(&setup, "warm", &[repo]);
    let second = push_branch(&setup.api, "other");
    packed_branch(&setup.api, "fix", &second);
    git(&setup.api.origin, &["update-ref", "-d", "refs/heads/other"]);
    open_pull_request(&setup.api, 7, &first);
    open_pull_request(&setup.api, 8, &second);
    setup
}

#[test]
fn a_branch_whose_name_another_has_but_for_letter_case_is_refused() {
    for (start, taken, other) in [
        (on("Fix"), "Fix", "fix"),
        (on("fix"), "fix", "Fix"),
        (pull(7), "Fix", "fix"),
        (pull(8), "fix", "Fix"),
    ] {
        for named_by_url in [false, true] {
            let setup = with_a_shared_name();
            let repo = if named_by_url {
                origin_of(&setup.api)
            } else {
                Repo::new(&setup.api.clone)
            };
            assert_eq!(
                refused(&setup, &[repo.starting_on(start.clone())], 0),
                StartRefused::SharedName {
                    branch: branch(taken),
                    other: other.to_owned(),
                },
                "{start:?}"
            );
        }
    }
}

/// An older mxv fetched `fix` into the file of `Fix`, so the mirror holds one
/// name with the commit of the other. git then refuses the fetch where the
/// file system ignores case, and mxv refuses the branch elsewhere.
#[test]
fn a_mirror_that_merged_two_names_never_starts_a_clone() {
    let setup = with_a_shared_name();
    let warm = setup.workspaces.find(&name("warm")).unwrap().unwrap();
    let mirror = warm.checkouts[0].mirror().unwrap();
    git(
        mirror,
        &[
            "--git-dir=.",
            "update-ref",
            "refs/heads/Fix",
            "refs/heads/main",
        ],
    );
    let repo = Repo::new(&setup.api.clone).starting_on(on("Fix"));
    let ran =
        setup
            .workspaces
            .create_repos(&setup.root, &name("triage"), &[repo], Mode::Change, None);
    match ran {
        Ok(NewOutcome::StartRefused(refusal)) => {
            assert!(matches!(refusal.reason, StartRefused::SharedName { .. }));
        }
        Err(Error::MirrorFetchFailed { message, .. }) => {
            assert!(message.contains("letter case"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(setup.workspaces.find(&name("triage")).unwrap(), None);
}

#[test]
fn two_names_that_differ_in_letter_case_stop_no_workspace_on_a_new_branch() {
    let setup = with_a_shared_name();
    for text in ["one", "two"] {
        let workspace = created(&setup, text, &[Repo::new(&setup.api.clone)]);
        assert_eq!(head_branch(&workspace.checkouts[0].path), text);
    }
}

#[test]
fn an_origin_without_a_default_branch_fails_with_a_start_too() {
    let setup = setup();
    push_branch(&setup.api, "login");
    git(
        &setup.api.origin,
        &["symbolic-ref", "HEAD", "refs/heads/nothing"],
    );
    let repo = origin_of(&setup.api).starting_on(on("login"));
    for mode in [Mode::DryRun, Mode::Change] {
        let error = setup
            .workspaces
            .create_repos(
                &setup.root,
                &name("triage"),
                std::slice::from_ref(&repo),
                mode,
                None,
            )
            .unwrap_err();
        assert!(matches!(error, Error::OriginNoBranch { .. }), "{error:?}");
        assert_eq!(setup.workspaces.find(&name("triage")).unwrap(), None);
    }
}

#[test]
fn add_starts_the_new_checkout_on_the_origins_branch() {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let tip = push_branch(&setup.web, "login");
    git(&setup.web.clone, &["branch", "triage"]);
    let repo = Repo::new(&setup.web.clone).starting_on(on("login"));
    let outcome = add(&setup, &repo, Mode::Change);
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let added = &workspace.checkouts[1];
    assert_eq!(added.branch, "login");
    assert_eq!(added.commit.as_deref(), Some(tip.as_str()));
    assert_eq!(upstream(&added.path), "origin/login");
    assert_eq!(head_branch(&workspace.checkouts[0].path), "triage");
}

#[test]
fn add_refuses_a_start_and_leaves_the_workspace_as_it_was() {
    let setup = setup();
    let before = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    let agents = fs::read_to_string(before.agents_file()).unwrap();
    for (start, reason) in [
        (on("gone"), StartRefused::BranchNotFound(branch("gone"))),
        (on("main"), StartRefused::DefaultBranch(branch("main"))),
        (
            pull(7),
            StartRefused::PullRequestNotFound(NonZeroU64::new(7).unwrap()),
        ),
    ] {
        for mode in [Mode::DryRun, Mode::Change] {
            let repo = Repo::new(&setup.web.clone).starting_on(start.clone());
            let outcome = add(&setup, &repo, mode);
            let AddOutcome::StartRefused(refusal) = outcome else {
                panic!("{outcome:?}");
            };
            assert_eq!(refusal.reason, reason);
            assert_eq!(
                setup.workspaces.find(&name("triage")).unwrap().as_ref(),
                Some(&before)
            );
            assert!(!before.path.join("web").exists());
        }
    }
    assert_eq!(fs::read_to_string(before.agents_file()).unwrap(), agents);
}

fn add(setup: &Setup, repo: &Repo, mode: Mode) -> AddOutcome {
    setup
        .workspaces
        .add(&name("triage"), repo, mode, None)
        .unwrap()
}

/// How far an `mxv add` that a kill stopped had made the clone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// Only the record names the checkout.
    Recorded,
    /// The clone has no branch of its own yet.
    Cloned,
    /// The branch exists and tracks nothing.
    Branched,
    /// The branch tracks the origin's, and is not checked out.
    Tracking,
    /// The branch is checked out, and the record has no commit.
    Switched,
}

const STOPS: [Stop; 5] = [
    Stop::Recorded,
    Stop::Cloned,
    Stop::Branched,
    Stop::Tracking,
    Stop::Switched,
];

/// Returns a workspace `triage` of `api` to which an `mxv add` of `web` on
/// the branch `started` stopped at `stop`, and the clone's directory.
fn stopped_at(stop: Stop, started: &str) -> (Setup, PathBuf) {
    let setup = setup();
    created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    push_branch(&setup.web, started);
    let repo = Repo::new(&setup.web.clone).starting_on(on(started));
    let outcome = add(&setup, &repo, Mode::Change);
    let AddOutcome::Added(mut workspace) = outcome else {
        panic!("{outcome:?}");
    };
    let checkout = workspace.checkouts.last_mut().unwrap();
    let path = checkout.path.clone();
    let mirror = checkout.mirror().unwrap().to_path_buf();
    checkout.commit = None;
    setup.workspaces.store.update(&mut workspace).unwrap();
    if stop != Stop::Switched {
        fs::remove_dir_all(&path).unwrap();
    }
    let url = Git.origin_url(&setup.web.clone).unwrap();
    if !matches!(stop, Stop::Recorded | Stop::Switched) {
        Git.clone_mirror(&mirror, &path, &url).unwrap();
    }
    let start = format!("refs/remotes/origin/{started}");
    if matches!(stop, Stop::Branched | Stop::Tracking) {
        Git.create_branch(&path, started, &start).unwrap();
    }
    if stop == Stop::Tracking {
        Git.set_upstream(&path, started, "origin", &format!("refs/heads/{started}"))
            .unwrap();
    }
    (setup, path)
}

#[test]
fn the_same_add_finishes_a_start_that_stopped_at_any_step() {
    // The branch `triage` has the workspace's name.
    for started in ["login", "triage"] {
        for stop in STOPS {
            let (setup, path) = stopped_at(stop, started);
            let repo = Repo::new(&setup.web.clone).starting_on(on(started));
            let outcome = add(&setup, &repo, Mode::Change);
            let AddOutcome::Added(workspace) = outcome else {
                panic!("{stop:?} {started}: {outcome:?}");
            };
            let tip = text(&setup.web.origin, &["rev-parse", started]);
            assert_eq!(workspace.checkouts[1].commit, Some(tip), "{stop:?}");
            assert_eq!(head_branch(&path), started, "{stop:?}");
            assert_eq!(upstream(&path), format!("origin/{started}"), "{stop:?}");
            assert_eq!(text(&path, &["status", "--porcelain"]), "", "{stop:?}");
        }
    }
}

#[test]
fn a_finished_clone_on_the_workspaces_name_is_kept_only_for_an_add_with_the_same_start() {
    let (setup, path) = stopped_at(Stop::Switched, "triage");
    let main = text(&setup.web.origin, &["rev-parse", "main"]);
    let outcome = add(&setup, &Repo::new(&setup.web.clone), Mode::Change);
    let AddOutcome::Added(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(workspace.checkouts[1].commit, Some(main));
    assert_eq!(head_branch(&path), "triage");
    let checkout = &workspace.checkouts[1].path;
    assert_eq!(Git.upstream(checkout, "triage").unwrap(), None);
}

#[test]
fn an_add_without_the_start_keeps_a_stopped_clone_that_holds_a_commit_of_its_own() {
    let (setup, path) = stopped_at(Stop::Switched, "triage");
    let own = commit(&path, "own.md");
    let outcome = add(&setup, &Repo::new(&setup.web.clone), Mode::Change);
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { .. }),
        "{outcome:?}"
    );
    assert_eq!(text(&path, &["rev-parse", "HEAD"]), own);
}

const NOTHING: Allow = Allow {
    discard_changes: false,
    delete_unmerged: false,
};

#[test]
fn a_removal_of_a_stopped_start_keeps_a_commit_of_its_own() {
    let (setup, path) = stopped_at(Stop::Switched, "triage");
    let plan = || {
        setup
            .workspaces
            .plan_removal(&name("triage"), NOTHING)
            .unwrap()
    };
    assert!(matches!(plan(), RemovalPlan::Ready(_)));
    commit(&path, "own.md");
    assert!(matches!(plan(), RemovalPlan::Unpushed { .. }));
}

#[test]
fn a_removal_refuses_an_unpushed_commit_on_the_origins_branch_and_takes_a_pushed_one() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let workspace = created(&setup, "triage", &[on_login(&setup)]);
    let checkout = &workspace.checkouts[0].path;
    let plan = |setup: &Setup| {
        setup
            .workspaces
            .plan_removal(&name("triage"), NOTHING)
            .unwrap()
    };
    assert!(matches!(plan(&setup), RemovalPlan::Ready(_)));
    commit(checkout, "fix.md");
    assert!(
        matches!(plan(&setup), RemovalPlan::Unpushed { .. }),
        "an unpushed commit is not refused"
    );
    git(checkout, &["push", "--quiet"]);
    assert!(matches!(plan(&setup), RemovalPlan::Ready(_)));
}

/// A source of pull requests in which the one from `login` into `main` is
/// merged.
struct LoginMerged;

impl PullRequests for LoginMerged {
    fn merged(&self, _: &Path, branch: &str, base: &str, _: &str) -> PullRequestAnswer {
        if branch == "login" && base == "main" {
            PullRequestAnswer::Merged
        } else {
            PullRequestAnswer::NotMerged
        }
    }
}

#[test]
fn the_merged_check_takes_a_fix_round_that_was_squash_merged_and_keeps_a_review() {
    let setup = setup();
    push_branch(&setup.api, "login");
    let review = created(&setup, "review", &[on_login(&setup)]);
    let fix = created(&setup, "fix", &[on_login(&setup)]);
    let checkout = &fix.checkouts[0].path;
    commit(checkout, "fix.md");
    git(checkout, &["push", "--quiet"]);
    git(&setup.api.origin, &["update-ref", "-d", "refs/heads/login"]);
    let verdict = |workspace| {
        let tips = setup.workspaces.merge_tips(workspace).unwrap();
        setup
            .workspaces
            .merge_verdict(workspace, &tips, &LoginMerged)
            .unwrap()
    };
    assert_eq!(verdict(&fix), Verdict::Merged);
    assert!(matches!(verdict(&review), Verdict::Kept(_)));
}
