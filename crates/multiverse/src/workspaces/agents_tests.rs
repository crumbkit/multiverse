//! The tests of what `add` does to a workspace's `AGENTS.md` that a person
//! wrote in, when it succeeds, fails, or is killed and run again.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that they and the code under test write"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use super::multi_tests::{Setup, created, name, setup};
use crate::error::Error;
use crate::git::Git;
use crate::testing::{fixture_named, push_branch, write};
use crate::workspaces::{AddOutcome, Mode, Repo, Start, Workspaces};

/// A workspace manifest that refers to a unit that no file declares, so the
/// merged manifest fails.
const BROKEN: &str = "[processes.proxy]\nargv = [\"true\"]\ndepends_on = [\"web-missing\"]\n";

/// Returns a setup whose workspace `triage` holds `api`, and the path of the
/// workspace's `AGENTS.md`.
fn with_api() -> (Setup, PathBuf) {
    let setup = setup();
    let workspace = created(&setup, "triage", &[Repo::new(&setup.api.clone)]);
    (setup, workspace.agents_file())
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn bits(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

fn set_bits(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn add(setup: &Setup, repo: &Repo) -> Result<AddOutcome, Error> {
    setup
        .workspaces
        .add(&name("triage"), repo, Mode::Change, None)
}

/// Adds `web`, and returns whether `add` listed it in `AGENTS.md`.
fn lists_web(setup: &Setup) -> bool {
    lists(&add(setup, &Repo::new(&setup.web.clone)).unwrap())
}

fn lists(outcome: &AddOutcome) -> bool {
    let unlisted = matches!(outcome, AddOutcome::AddedUnlisted(_));
    assert!(
        unlisted || matches!(outcome, AddOutcome::Added(_)),
        "{outcome:?}"
    );
    !unlisted
}

/// Returns the text that mxv writes for the workspace `triage` as its record
/// has it now.
fn generated(setup: &Setup) -> String {
    let workspace = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    setup
        .workspaces
        .written_agents(&workspace)
        .unwrap()
        .remove(0)
}

fn stop_at(workspaces: &mut Workspaces<Git>, step: &'static str) {
    fn fail(path: &str) -> Error {
        Error::Unwritable {
            path: path.into(),
            source: std::io::Error::other("the test fails this step"),
        }
    }
    workspaces.checkpoint = match step {
        "agents" => |at| {
            if at == "agents" {
                Err(fail(at))
            } else {
                Ok(())
            }
        },
        "manifest" => |at| {
            if at == "manifest" {
                Err(fail(at))
            } else {
                Ok(())
            }
        },
        _ => crate::archive::no_checkpoint,
    };
}

/// Runs an `add` of `repo` that dies at the step `at`, with none of its own
/// cleanup, as after a kill.
fn killed(setup: &mut Setup, repo: &Repo, at: &'static str) {
    setup.workspaces.checkpoint = match at {
        "recorded" => |step| {
            assert_ne!(step, "recorded", "killed");
            Ok(())
        },
        "agents" => |step| {
            assert_ne!(step, "agents", "killed");
            Ok(())
        },
        _ => |step| {
            assert_ne!(step, "manifest", "killed");
            Ok(())
        },
    };
    assert!(catch_unwind(AssertUnwindSafe(|| add(setup, repo))).is_err());
    setup.workspaces.checkpoint = crate::archive::no_checkpoint;
}

#[test]
fn add_keeps_the_lines_before_and_after_the_generated_text() {
    for (before, after) in [
        ("My notes\n\n", ""),
        ("", "\nMy notes\n"),
        ("Caf\u{e9}\r\n\n", "\n## Mine\n\nno line end"),
    ] {
        let (setup, agents) = with_api();
        write(&agents, format!("{before}{}{after}", read(&agents)));
        assert!(lists_web(&setup));
        let now = generated(&setup);
        assert!(now.contains("`web/`"), "{now}");
        assert_eq!(read(&agents), format!("{before}{now}{after}"));
    }
}

#[test]
fn a_second_and_a_third_add_keep_the_lines_of_a_person() {
    let (setup, agents) = with_api();
    write(&agents, format!("Top\n{}End\n", read(&agents)));
    assert!(lists_web(&setup));
    let docs = fixture_named("docs");
    assert!(lists(&add(&setup, &Repo::new(&docs.clone)).unwrap()));
    let site = fixture_named("site");
    assert!(lists(&add(&setup, &Repo::new(&site.clone)).unwrap()));
    assert_eq!(read(&agents), format!("Top\n{}End\n", generated(&setup)));
}

#[test]
fn add_replaces_the_text_of_an_earlier_release_and_keeps_the_lines_around_it() {
    // The texts of 0.18.0, and of 0.17.0 and earlier.
    for index in [1, 2] {
        let (setup, agents) = with_api();
        let workspace = setup.workspaces.find(&name("triage")).unwrap().unwrap();
        let texts = setup.workspaces.written_agents(&workspace).unwrap();
        assert_ne!(texts[index], texts[0]);
        write(&agents, format!("Top\n{}End\n", texts[index]));
        assert!(lists_web(&setup));
        assert_eq!(read(&agents), format!("Top\n{}End\n", generated(&setup)));
    }
}

#[test]
fn add_leaves_a_file_alone_that_holds_no_generated_text_or_two_of_them() {
    let edits: [fn(&str) -> String; 4] = [
        |text| text.replacen("## Checkouts\n", "## Checkouts\n\nMy line\n", 1),
        |text| format!("{text}{text}"),
        |_| "Only mine\n".to_owned(),
        |_| String::new(),
    ];
    for edit in edits {
        let (setup, agents) = with_api();
        let mine = edit(&read(&agents));
        write(&agents, &mine);
        set_bits(&agents, 0o640);
        assert!(!lists_web(&setup));
        assert_eq!(read(&agents), mine);
        assert_eq!(bits(&agents), 0o640);
        let workspace = setup.workspaces.find(&name("triage")).unwrap().unwrap();
        assert!(workspace.checkouts[1].commit.is_some());
    }
}

#[test]
fn add_leaves_a_file_alone_that_is_not_utf_8() {
    let (setup, agents) = with_api();
    let mut bytes = read(&agents).into_bytes();
    bytes.push(0xff);
    write(&agents, &bytes);
    assert!(!lists_web(&setup));
    assert_eq!(fs::read(&agents).unwrap(), bytes);
}

#[test]
fn add_follows_no_link_and_replaces_nothing_that_is_no_regular_file() {
    let (setup, agents) = with_api();
    let outside = setup.root.join("outside.md");
    let text = read(&agents);
    write(&outside, &text);
    fs::remove_file(&agents).unwrap();
    symlink(&outside, &agents).unwrap();
    assert!(!lists_web(&setup));
    assert_eq!(fs::read_link(&agents).unwrap(), outside);
    assert_eq!(read(&outside), text);

    for target in ["gone.md", "directory"] {
        let (setup, agents) = with_api();
        fs::remove_file(&agents).unwrap();
        if target == "directory" {
            fs::create_dir(&agents).unwrap();
        } else {
            symlink(target, &agents).unwrap();
        }
        assert!(!lists_web(&setup), "{target}");
        assert!(!fs::symlink_metadata(&agents).unwrap().is_file());
        assert!(!agents.with_file_name(target).is_file());
    }
}

#[test]
fn add_writes_a_missing_agents_file_and_a_failed_add_removes_it_again() {
    let (mut setup, agents) = with_api();
    fs::remove_file(&agents).unwrap();
    stop_at(&mut setup.workspaces, "agents");
    assert!(add(&setup, &Repo::new(&setup.web.clone)).is_err());
    assert!(!agents.exists());
    stop_at(&mut setup.workspaces, "none");
    assert!(lists_web(&setup));
    assert_eq!(read(&agents), generated(&setup));
}

#[test]
fn add_keeps_the_permission_bits_of_the_agents_file() {
    let (setup, agents) = with_api();
    set_bits(&agents, 0o600);
    assert!(lists_web(&setup));
    assert_eq!(bits(&agents), 0o600);
}

/// Checks that the workspace is as it was before an `add` of `web` that
/// failed: `AGENTS.md` holds `text` with the bits 0640, and the record names
/// one checkout.
fn as_it_was(setup: &Setup, agents: &Path, text: &str) {
    assert_eq!(read(agents), text);
    assert_eq!(bits(agents), 0o640);
    let workspace = setup.workspaces.find(&name("triage")).unwrap().unwrap();
    assert_eq!(workspace.checkouts.len(), 1);
    assert!(!setup.root.join("triage/web").exists());
}

#[test]
fn a_failed_add_puts_back_the_bytes_and_the_bits_of_the_agents_file() {
    let edits: [fn(&str) -> String; 2] = [
        |text| format!("Top\n{text}End\n"),
        |text| text.replacen("## Checkouts\n", "## Checkouts\n\nMy line\n", 1),
    ];
    for edit in edits {
        for step in ["origin", "merged", "agents", "manifest"] {
            let (mut setup, agents) = with_api();
            let mine = edit(&read(&agents));
            write(&agents, &mine);
            set_bits(&agents, 0o640);
            let repo = Repo::new(&setup.web.clone);
            match step {
                "origin" => fs::remove_dir_all(&setup.web.origin).unwrap(),
                "merged" => {}
                step => stop_at(&mut setup.workspaces, step),
            }
            let broken = BROKEN.into();
            let manifest = (step == "merged").then_some(&broken);
            let ended = setup
                .workspaces
                .add(&name("triage"), &repo, Mode::Change, manifest);
            assert!(
                matches!(ended, Err(_) | Ok(AddOutcome::ManifestRefused(_))),
                "{step}: {ended:?}"
            );
            as_it_was(&setup, &agents, &mine);
        }
    }
}

#[test]
fn a_killed_add_that_is_run_again_ends_in_the_same_agents_file() {
    for at in ["recorded", "agents", "manifest"] {
        let (mut setup, agents) = with_api();
        write(&agents, format!("Top\n{}End\n", read(&agents)));
        set_bits(&agents, 0o640);
        let repo = Repo::new(&setup.web.clone);
        killed(&mut setup, &repo, at);
        let left = fs::metadata(&agents).unwrap();
        assert!(lists_web(&setup), "{at}");
        assert_eq!(read(&agents), format!("Top\n{}End\n", generated(&setup)));
        assert_eq!(bits(&agents), 0o640);
        if at != "recorded" {
            use std::os::unix::fs::MetadataExt as _;
            let now = fs::metadata(&agents).unwrap();
            assert_eq!(now.ino(), left.ino(), "{at}: mxv wrote the file again");
        }
    }
}

#[test]
fn a_killed_add_that_is_run_again_on_another_branch_lists_that_branch() {
    // A second kill can come right after the second run wrote its record.
    for killed_again in [false, true] {
        let (mut setup, agents) = with_api();
        push_branch(&setup.web, "login");
        write(&agents, format!("Top\n{}End\n", read(&agents)));
        let repo = Repo::new(&setup.web.clone);
        let on_login = repo
            .clone()
            .starting_on(Start::Branch("login".parse().unwrap()));
        killed(&mut setup, &on_login, "agents");
        assert!(read(&agents).contains("`login`"));
        if killed_again {
            killed(&mut setup, &repo, "recorded");
        }
        assert!(lists_web(&setup));
        let now = generated(&setup);
        assert!(!now.contains("`login`"), "{now}");
        assert_eq!(read(&agents), format!("Top\n{now}End\n"));
    }
}

#[test]
fn a_killed_add_that_is_run_again_and_fails_no_longer_lists_the_checkout() {
    for clone_is_gone in [false, true] {
        let (mut setup, agents) = with_api();
        let mine = format!("Top\n{}End\n", read(&agents));
        write(&agents, &mine);
        set_bits(&agents, 0o640);
        let repo = Repo::new(&setup.web.clone);
        killed(&mut setup, &repo, "agents");
        assert!(read(&agents).contains("`web/`"));
        if clone_is_gone {
            fs::remove_dir_all(setup.root.join("triage/web")).unwrap();
            fs::remove_dir_all(&setup.web.origin).unwrap();
            assert!(add(&setup, &repo).is_err());
        } else {
            stop_at(&mut setup.workspaces, "manifest");
            assert!(add(&setup, &repo).is_err());
        }
        as_it_was(&setup, &agents, &mine);
    }
}

#[test]
fn a_failed_add_that_keeps_a_clone_with_work_puts_the_agents_file_back() {
    let (mut setup, agents) = with_api();
    let mine = format!("Top\n{}End\n", read(&agents));
    write(&agents, &mine);
    let repo = Repo::new(&setup.web.clone);
    killed(&mut setup, &repo, "agents");
    write(setup.root.join("triage/web/notes.md"), "draft\n");
    let broken = BROKEN.into();
    let outcome = setup
        .workspaces
        .add(&name("triage"), &repo, Mode::Change, Some(&broken))
        .unwrap();
    assert!(
        matches!(outcome, AddOutcome::ResumeBlocked { .. }),
        "{outcome:?}"
    );
    assert_eq!(read(&agents), mine);
    assert!(lists_web(&setup));
    assert_eq!(read(&agents), format!("Top\n{}End\n", generated(&setup)));
}

#[test]
fn a_failed_add_puts_back_the_earlier_manifest_with_its_bits_or_removes_the_new_one() {
    let next = "disposable = [\"web/cache/\"]\n".into();
    for earlier in [Some(0o600), Some(0o604), None] {
        let (mut setup, _) = with_api();
        let file = setup.root.join("triage/mxv.toml");
        let first = "disposable = [\"cache/\"]\n";
        if let Some(mode) = earlier {
            write(&file, first);
            set_bits(&file, mode);
        }
        stop_at(&mut setup.workspaces, "manifest");
        let repo = Repo::new(&setup.web.clone);
        let ended = setup
            .workspaces
            .add(&name("triage"), &repo, Mode::Change, Some(&next));
        assert!(ended.is_err(), "{ended:?}");
        match earlier {
            Some(mode) => {
                assert_eq!(read(&file), first);
                assert_eq!(bits(&file), mode);
            }
            None => assert!(!file.exists()),
        }
    }
}
