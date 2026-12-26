//! The tests of an archive of a workspace that started on a branch of its
//! origin, and of an `AGENTS.md` that an earlier release or an `add` wrote.

use super::test_output::with_remove_alone;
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
    let setup = setup(Kind::Clone);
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
    let mirror = restored.checkouts[0].mirror().unwrap();
    let head = git(mirror, &["--git-dir=.", "symbolic-ref", "HEAD"]);
    assert_eq!(head.trim(), "refs/heads/main");
    git(&setup.checkout(), &["push", "--quiet"]);
    let pushed = git(&setup.fixture.origin, &["rev-parse", "login"]);
    assert_eq!(pushed.trim(), commit);
}

#[test]
fn the_agents_file_of_a_workspace_on_the_origins_branch_is_not_carried() {
    let setup = setup(Kind::Clone);
    created_on_login(&setup);
    let agents = setup.root.join("triage/AGENTS.md");
    let text = fs::read_to_string(&agents).unwrap();
    assert!(
        text.contains("on the branch `login`. Its base is `refs/remotes/origin/main`."),
        "{text}"
    );
    let archive = setup.archive();
    assert!(archive.root.is_empty(), "{:?}", archive.root);
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), text);
}

/// Archives a workspace whose `AGENTS.md` holds what `earlier` makes of the
/// text that this release writes, and checks that the archive takes the
/// file for mxv's own and that a restore writes this release's text.
fn takes_the_text_of_an_earlier_release(setup: &Setup, earlier: impl Fn(&str) -> String) {
    let agents = setup.root.join("triage/AGENTS.md");
    let now = fs::read_to_string(&agents).unwrap();
    let old = earlier(&now);
    assert_ne!(old, now);
    write(&agents, &old);
    let archive = setup.archive();
    assert!(archive.root.is_empty(), "{:?}", archive.root);
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), now);
}

/// Returns `text` as mxv 0.18.0 wrote it for a clone: with one start for the
/// branch `login`, and with `mxv remove` as the only way to finish.
fn as_0_18_0(text: &str) -> String {
    with_remove_alone(text, Kind::Clone).replace(
        "`login`. Its base is `refs/remotes/origin/main`.",
        "`login`, which started from `refs/remotes/origin/main`.",
    )
}

/// Returns `text` with the `mxv cd` command that releases up to 0.17.0 wrote.
fn with_the_first_cd(text: &str) -> String {
    text.replace(
        "`mxv cd triage && cd \"$(mxv cd triage)\"`",
        "`cd \"$(mxv cd triage)\"`",
    )
}

#[test]
fn an_agents_file_that_0_18_0_restored_on_another_branch_is_mxvs_own() {
    let setup = setup(Kind::Clone);
    created_on_login(&setup);
    takes_the_text_of_an_earlier_release(&setup, as_0_18_0);
}

#[test]
fn an_agents_file_that_0_17_0_wrote_is_mxvs_own_on_either_branch() {
    let on_login = setup(Kind::Clone);
    created_on_login(&on_login);
    takes_the_text_of_an_earlier_release(&on_login, |text| with_the_first_cd(&as_0_18_0(text)));
    let on_name = setup(Kind::Clone);
    on_name.create();
    takes_the_text_of_an_earlier_release(&on_name, |text| with_the_first_cd(&as_0_18_0(text)));
}

#[test]
fn an_edit_of_the_text_of_an_earlier_release_is_the_persons() {
    let setup = setup(Kind::Clone);
    created_on_login(&setup);
    let agents = setup.root.join("triage/AGENTS.md");
    let mut text = as_0_18_0(&fs::read_to_string(&agents).unwrap());
    text.push_str("\nMY NOTES\n");
    write(&agents, &text);
    let archive = setup.archive();
    assert!(archive.root.iter().any(|entry| entry.path == "AGENTS.md"));
    setup.restore();
    assert_eq!(fs::read_to_string(&agents).unwrap(), text);
}

#[test]
fn an_archive_after_an_add_keeps_the_lines_of_a_person_and_a_restore_brings_them_back() {
    for mine in [true, false] {
        let setup = setup(Kind::Clone);
        setup.create();
        let agents = setup.root.join("triage/AGENTS.md");
        if mine {
            let text = fs::read_to_string(&agents).unwrap();
            write(&agents, format!("Top\n{text}End\n"));
        }
        let web = crate::testing::fixture_named("web");
        let outcome = setup
            .workspaces
            .add(&name(), &Repo::new(&web.clone), Mode::Change, None)
            .unwrap();
        assert!(matches!(outcome, AddOutcome::Added(_)), "{outcome:?}");
        let text = fs::read_to_string(&agents).unwrap();
        assert_eq!(text.starts_with("Top\n# Workspace"), mine, "{text}");
        assert!(text.contains("`web/`"), "{text}");
        let archive = setup.archive();
        let carried = archive.root.iter().any(|entry| entry.path == "AGENTS.md");
        assert_eq!(carried, mine);
        assert!(!agents.exists());
        setup.restore();
        assert_eq!(fs::read_to_string(&agents).unwrap(), text);
    }
}
