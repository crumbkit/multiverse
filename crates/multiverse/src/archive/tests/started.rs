//! The tests of an archive of a workspace that started on a branch of its
//! origin, and of `AGENTS.md` regeneration on restore.

use super::*;
use crate::workspaces::{AddOutcome, Start};

/// Creates the workspace `triage` on the branch `login` of the origin.
fn created_on_login(setup: &Setup) -> Workspace {
    crate::testing::push_branch(&setup.fixture, "login");
    let start = Start::Branch("login".parse().unwrap());
    let repos = [Repo::new(&setup.fixture.clone).starting_on(start)];
    let outcome = setup
        .workspaces
        .create_repos(&setup.root, &name(), &repos, Mode::Change, None)
        .unwrap();
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

fn upstream(setup: &Setup) -> Option<String> {
    Git.upstream(&setup.checkout(), "login").unwrap()
}

#[test]
fn an_archive_and_a_restore_keep_the_branch_its_upstream_and_an_unpushed_commit() {
    let setup = setup();
    created_on_login(&setup);
    git(
        &setup.checkout(),
        &["commit", "--quiet", "--allow-empty", "-m", "Local"],
    );
    let commit = setup.head();
    setup.archive();
    assert!(!setup.checkout().exists());
    setup.restore();
    assert_eq!(branch(&setup.checkout()), "login");
    assert_eq!(setup.head(), commit);
    assert_eq!(upstream(&setup).as_deref(), Some("refs/heads/login"));
    let restored = setup.workspaces.find(&name()).unwrap().unwrap();
    assert_eq!(restored.checkouts[0].branch, "login");
    assert_eq!(restored.checkouts[0].base, "refs/remotes/origin/main");
    let mirror = restored.checkouts[0].mirror();
    let head = git(mirror, &["--git-dir=.", "symbolic-ref", "HEAD"]);
    assert_eq!(head.trim(), "refs/heads/main");
    git(&setup.checkout(), &["push", "--quiet"]);
    let pushed = git(&setup.fixture.origin, &["rev-parse", "login"]);
    assert_eq!(pushed.trim(), commit);
}

#[test]
fn the_agents_file_of_a_workspace_on_the_origins_branch_is_regenerated_on_restore() {
    let setup = setup();
    created_on_login(&setup);
    let agents = setup.root.join("triage/AGENTS.md");
    let text = fs::read_to_string(&agents).unwrap();
    assert!(
        text.contains("on the branch `login`. Its base is `refs/remotes/origin/main`."),
        "{text}"
    );
    setup.archive();
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), text);
}

#[test]
fn an_archive_after_an_add_regenerates_agents_on_restore() {
    let setup = setup();
    setup.create();
    let web = crate::testing::fixture_named("web");
    let outcome = setup
        .workspaces
        .add(&name(), &Repo::new(&web.clone), Mode::Change, None)
        .unwrap();
    assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
    let agents = setup.root.join("triage/AGENTS.md");
    let text = fs::read_to_string(&agents).unwrap();
    assert!(text.contains("`web/`"), "{text}");
    setup.archive();
    assert!(!agents.exists());
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), text);
}
