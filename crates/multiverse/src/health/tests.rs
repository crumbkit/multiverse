use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use phase::WorkspaceId;

use super::{Broken, Health, Problem, Repair};
use crate::archive::{
    Archive, ArchiveId, ArchiveRecords, ArchiveState, ArchivedCheckout, Kept,
    NO_HOST_ARCHIVE_VERSION, OLDER_ARCHIVE_VERSION,
};
use crate::error::Error;
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::record::{Checkout, Workspace, WorkspaceKind, WorkspaceState};
use crate::store::Records;
use crate::testing::{fixture, git, unmade_clone};

/// Classifies `records` and `archives`, reading pins through git.
fn classify(records: &Records, archives: &ArchiveRecords) -> Health {
    super::classify(&Git, records, archives)
}

/// Returns `archive` with one checkout `app` whose pin lies in
/// `repository` and names `commit`.
fn with_checkout(mut archive: Archive, repository: &Path, commit: &str) -> Archive {
    archive.kind = WorkspaceKind::Worktree;
    archive.checkouts = vec![ArchivedCheckout {
        folder: "app".to_owned(),
        path: archive.path.join("app"),
        source: repository.to_path_buf(),
        origin: None,
        branch: archive.name.to_string(),
        detached: false,
        base: "refs/remotes/origin/main".to_owned(),
        upstream: None,
        upstream_remote: None,
        commit: commit.to_owned(),
        mirror: None,
        pin: format!("refs/mxv/archives/{}/app/head", archive.id),
        local_only: Vec::new(),
        kept: Kept::default(),
    }];
    archive
}

fn name(text: &str) -> WorkspaceName {
    text.parse().unwrap()
}

fn id(digit: char) -> WorkspaceId {
    WorkspaceId::try_from(std::iter::repeat_n(digit, 32).collect::<String>()).unwrap()
}

fn archive_id(digit: char) -> ArchiveId {
    ArchiveId::try_from(std::iter::repeat_n(digit, 32).collect::<String>()).unwrap()
}

/// Returns the record of a workspace `text` under `root` with the id
/// `digit` and the checkouts `folders`, and makes each checkout's
/// directory.
pub(super) fn workspace(root: &Path, text: &str, digit: char, folders: &[&str]) -> Workspace {
    let path = root.join(text);
    let checkouts = folders
        .iter()
        .map(|folder| {
            let checkout = path.join(folder);
            fs::create_dir_all(&checkout).unwrap();
            Checkout::new(
                (*folder).to_owned(),
                &root.join("src").join(folder),
                checkout,
                text.to_owned(),
                "refs/remotes/origin/main".to_owned(),
                unmade_clone(),
            )
        })
        .collect();
    let mut workspace = Workspace::new(name(text), path, checkouts);
    workspace.id = Some(id(digit));
    workspace.set_state(WorkspaceState::Live);
    workspace
}

/// Returns an archive of the workspace `text` with the id `digit`, in
/// `state`. The archive's own id is made of `digit` too.
pub(super) fn archive(text: &str, digit: char, state: ArchiveState) -> Archive {
    Archive {
        version: NO_HOST_ARCHIVE_VERSION,
        id: archive_id(digit),
        state,
        time: 0,
        name: name(text),
        workspace_id: Some(id(digit)),
        kind: WorkspaceKind::Clone,
        path: PathBuf::from("/home/agent/mxv").join(text),
        ports: BTreeMap::new(),
        pinned: false,
        containers_ran: false,
        checkouts: Vec::new(),
        lost: Vec::new(),
        root: Vec::new(),
        manifest: None,
        manifest_mode: None,
        ignored: Vec::new(),
        host: None,
        host_files: Vec::new(),
        restoring: None,
    }
}

fn records(workspaces: Vec<Workspace>, problems: Vec<Error>) -> Records {
    Records {
        workspaces,
        problems,
    }
}

fn archives(archives: Vec<Archive>, problems: Vec<Error>) -> ArchiveRecords {
    ArchiveRecords { archives, problems }
}

fn corrupt(path: &Path) -> Error {
    Error::CorruptRecord {
        path: path.to_path_buf(),
        source: serde_json::from_str::<u32>("{").unwrap_err(),
    }
}

#[test]
fn a_whole_workspace_and_a_finished_archive_are_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let health = classify(
        &records(vec![workspace(dir.path(), "triage", '1', &["app"])], vec![]),
        &archives(vec![archive("docs", '2', ArchiveState::Archived)], vec![]),
    );
    assert!(health.workspaces.is_empty(), "{health:?}");
    assert!(health.archives.is_empty(), "{health:?}");
}

#[test]
fn a_retired_archive_with_no_workspace_is_finished_by_archiving_it_again() {
    let health = classify(
        &records(vec![], vec![]),
        &archives(vec![archive("old-api", '1', ArchiveState::Retired)], vec![]),
    );
    let expected = Broken {
        name: "old-api".to_owned(),
        problem: Problem::ArchiveUnfinished,
        repair: Some(Repair::Archive(name("old-api"))),
    };
    assert_eq!(health.archives, std::slice::from_ref(&expected));
    assert_eq!(health.workspaces, [expected]);
}

#[test]
fn a_retiring_archive_whose_workspace_was_removed_is_repaired_and_never_finished() {
    let health = classify(
        &records(vec![], vec![]),
        &archives(
            vec![archive("old-api", '1', ArchiveState::Retiring)],
            vec![],
        ),
    );
    let expected = Broken {
        name: "old-api".to_owned(),
        problem: Problem::ArchiveWorkspaceRemoved,
        repair: Some(Repair::Repair(name("old-api"))),
    };
    assert_eq!(health.archives, std::slice::from_ref(&expected));
    assert_eq!(health.workspaces, [expected]);
}

#[test]
fn a_retiring_archive_of_an_older_version_with_no_workspace_reads_as_retired() {
    let mut older = archive("old-api", '1', ArchiveState::Retiring);
    older.version = OLDER_ARCHIVE_VERSION;
    let health = classify(&records(vec![], vec![]), &archives(vec![older], vec![]));
    assert_eq!(health.archives[0].problem, Problem::ArchiveUnfinished);
    assert_eq!(
        health.archives[0].repair,
        Some(Repair::Archive(name("old-api")))
    );
}

#[test]
fn a_workspace_whose_state_names_the_archive_is_the_one_it_archives_whatever_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '2', &["app"]);
    triage.set_state(WorkspaceState::retiring(archive_id('1')));
    let health = classify(
        &records(vec![triage], vec![]),
        &archives(vec![archive("triage", '1', ArchiveState::Retiring)], vec![]),
    );
    let expected = Broken {
        name: "triage".to_owned(),
        problem: Problem::ArchiveNotStarted,
        repair: Some(Repair::Repair(name("triage"))),
    };
    assert_eq!(health.workspaces, std::slice::from_ref(&expected));
    assert_eq!(health.archives, [expected]);
}

#[test]
fn a_workspace_and_an_archive_of_this_version_that_both_lack_an_id_are_two_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["app"]);
    triage.id = None;
    let mut retiring = archive("triage", '1', ArchiveState::Retiring);
    retiring.workspace_id = None;
    let health = classify(
        &records(vec![triage], vec![]),
        &archives(vec![retiring], vec![]),
    );
    assert!(health.workspaces.is_empty(), "{health:?}");
    assert_eq!(
        health.archives[0].problem,
        Problem::ArchiveBesideNewerWorkspace
    );
}

#[test]
fn a_workspace_and_an_older_archive_that_both_lack_an_id_are_one_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["app"]);
    triage.id = None;
    let mut retiring = archive("triage", '1', ArchiveState::Retiring);
    retiring.workspace_id = None;
    retiring.version = OLDER_ARCHIVE_VERSION;
    let health = classify(
        &records(vec![triage], vec![]),
        &archives(vec![retiring], vec![]),
    );
    assert_eq!(health.workspaces[0].problem, Problem::ArchiveNotStarted);
    assert_eq!(health.archives[0].problem, Problem::ArchiveNotStarted);
}

/// Classifies the workspace `triage` with the checkouts `app` and `web`,
/// retiring into a `state` archive of it, after `change` changed its
/// directories, and returns the problem of the workspace's row.
fn stopped_archive_problem(state: ArchiveState, change: impl FnOnce(&Path)) -> Problem {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["app", "web"]);
    triage.set_state(WorkspaceState::retiring(archive_id('1')));
    change(&dir.path().join("triage"));
    let health = classify(
        &records(vec![triage], vec![]),
        &archives(vec![archive("triage", '1', state)], vec![]),
    );
    assert_eq!(health.workspaces.len(), 1, "{health:?}");
    assert_eq!(health.archives[0], health.workspaces[0]);
    health.workspaces[0].problem.clone()
}

#[test]
fn a_retiring_archive_beside_its_untouched_workspace_has_not_started_and_is_repaired() {
    assert_eq!(
        stopped_archive_problem(ArchiveState::Retiring, |_| {}),
        Problem::ArchiveNotStarted
    );
    assert_eq!(
        super::repair_of(&Problem::ArchiveNotStarted, &name("triage")),
        Repair::Repair(name("triage"))
    );
}

#[test]
fn an_archive_that_quarantined_or_deleted_one_checkout_is_finished_by_archiving_it() {
    fn quarantined(dir: &Path) {
        let held =
            crate::workspaces::beside(&dir.join("web"), &crate::Host::mxv().quarantine_suffix())
                .unwrap();
        crate::store::move_aside(&dir.join("web"), &held).unwrap();
    }
    fn deleted(dir: &Path) {
        fs::remove_dir_all(dir.join("web")).unwrap();
    }
    fn left_beside(dir: &Path) {
        fs::create_dir_all(
            crate::workspaces::beside(&dir.join("web"), &crate::Host::mxv().quarantine_suffix())
                .unwrap(),
        )
        .unwrap();
    }
    for (what, change) in [
        ("quarantined", quarantined as fn(&Path)),
        ("deleted", deleted),
        ("a quarantine beside the checkout", left_beside),
    ] {
        assert_eq!(
            stopped_archive_problem(ArchiveState::Retiring, change),
            Problem::ArchiveUnfinished,
            "{what}"
        );
    }
}

#[test]
fn a_quarantine_under_another_host_s_suffix_reads_as_unfinished_under_that_host() {
    let example = crate::Host::named("example").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["app", "web"]);
    triage.set_state(WorkspaceState::retiring(archive_id('1')));
    let web = dir.path().join("triage/web");
    fs::create_dir_all(crate::workspaces::beside(&web, &example.quarantine_suffix()).unwrap())
        .unwrap();
    let records = records(vec![triage], vec![]);
    let archives = archives(vec![archive("triage", '1', ArchiveState::Retiring)], vec![]);

    let under_example = super::classify_for(&Git, &records, &archives, &example);
    let under_mxv = classify(&records, &archives);

    assert_eq!(
        under_example.workspaces[0].problem,
        Problem::ArchiveUnfinished
    );
    assert_eq!(under_mxv.workspaces[0].problem, Problem::ArchiveNotStarted);
}

#[test]
fn a_retired_archive_beside_its_workspace_is_finished_by_archiving_it() {
    assert_eq!(
        stopped_archive_problem(ArchiveState::Retired, |_| {}),
        Problem::ArchiveUnfinished
    );
}

#[test]
fn a_retiring_archive_whose_workspace_directory_is_gone_is_finished_by_archiving_it() {
    let gone = |dir: &Path| {
        crate::store::move_aside(dir, &dir.with_extension("moved")).unwrap();
    };
    assert_eq!(
        stopped_archive_problem(ArchiveState::Retiring, gone),
        Problem::ArchiveUnfinished
    );
}

#[test]
fn a_workspace_whose_archive_stopped_after_retiring_its_checkouts_is_finished_by_archiving_it() {
    let dir = tempfile::tempdir().unwrap();
    let triage = workspace(dir.path(), "triage", '1', &["app"]);
    fs::remove_dir_all(dir.path().join("triage/app")).unwrap();
    let health = classify(
        &records(vec![triage], vec![]),
        &archives(vec![archive("triage", '1', ArchiveState::Retiring)], vec![]),
    );
    let expected = Broken {
        name: "triage".to_owned(),
        problem: Problem::ArchiveUnfinished,
        repair: Some(Repair::Archive(name("triage"))),
    };
    assert_eq!(health.workspaces, std::slice::from_ref(&expected));
    assert_eq!(health.archives, [expected]);
}

#[test]
fn an_unfinished_archive_beside_a_newer_workspace_is_named_on_the_archive_alone() {
    let dir = tempfile::tempdir().unwrap();
    let health = classify(
        &records(vec![workspace(dir.path(), "docs", '2', &["app"])], vec![]),
        &archives(vec![archive("docs", '1', ArchiveState::Retiring)], vec![]),
    );
    assert!(health.workspaces.is_empty(), "{health:?}");
    assert_eq!(
        health.archives,
        [Broken {
            name: "docs".to_owned(),
            problem: Problem::ArchiveBesideNewerWorkspace,
            repair: Some(Repair::Repair(name("docs"))),
        }]
    );
}

#[test]
fn a_dated_copy_that_a_stopped_repair_left_is_finished_by_repairing_the_old_name() {
    let dir = tempfile::tempdir().unwrap();
    let old = archive("docs", '1', ArchiveState::Retired);
    // The archive started at the epoch, so its first dated name is this.
    let dated = old.renamed(&name("docs-1970-01-01"));
    let health = classify(
        &records(vec![workspace(dir.path(), "docs", '2', &["app"])], vec![]),
        &archives(vec![old, dated], vec![]),
    );
    let both = |text: &str| Broken {
        name: text.to_owned(),
        problem: Problem::RenameUnfinished,
        repair: Some(Repair::Repair(name("docs"))),
    };
    assert_eq!(health.archives, [both("docs"), both("docs-1970-01-01")]);
    // The newer workspace docs is whole, so only the dated record shows
    // in the listing of the workspaces.
    assert_eq!(health.workspaces, [both("docs-1970-01-01")]);
}

#[test]
fn a_stopped_rename_with_no_workspace_left_names_one_repair_on_both_rows() {
    let old = archive("docs", '1', ArchiveState::Retired);
    let dated = old.renamed(&name("docs-1970-01-01"));
    let health = classify(
        &records(vec![], vec![]),
        &archives(vec![old, dated], vec![]),
    );
    let both = |text: &str| Broken {
        name: text.to_owned(),
        problem: Problem::RenameUnfinished,
        repair: Some(Repair::Repair(name("docs"))),
    };
    assert_eq!(health.archives, [both("docs"), both("docs-1970-01-01")]);
    assert_eq!(health.workspaces, [both("docs"), both("docs-1970-01-01")]);
}

#[test]
fn two_records_of_one_id_whose_names_are_not_dated_are_no_rename() {
    let old = archive("docs", '1', ArchiveState::Archived);
    let other = old.renamed(&name("notes"));
    let health = classify(
        &records(vec![], vec![]),
        &archives(vec![old, other], vec![]),
    );
    assert!(health.archives.is_empty(), "{health:?}");
}

#[test]
fn a_long_name_cut_before_a_dash_takes_a_dated_name_without_a_doubled_dash() {
    let long = format!("{}-{}", "a".repeat(49), "b".repeat(14));
    assert_eq!(long.len(), 64);
    let older = archive(&long, '1', ArchiveState::Retiring);
    let first = super::repair::dated_candidates(&older).next().unwrap();
    assert_eq!(first.as_str(), format!("{}-1970-01-01", "a".repeat(49)));
}

#[test]
fn the_dated_names_run_from_the_plain_date_to_the_suffix_99() {
    let older = archive("docs", '1', ArchiveState::Retiring);
    let names: Vec<String> = super::repair::dated_candidates(&older)
        .map(|name| name.to_string())
        .collect();
    assert_eq!(names.len(), 99);
    assert_eq!(names[0], "docs-1970-01-01");
    assert_eq!(names[1], "docs-1970-01-01-2");
    assert_eq!(names[98], "docs-1970-01-01-99");
}

#[test]
fn a_retired_archive_whose_pins_are_gone_is_repaired_and_not_finished() {
    let fixture = fixture();
    let commit = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let pinless = with_checkout(
        archive("old-api", '1', ArchiveState::Retired),
        &fixture.clone,
        commit.trim(),
    );
    let health = classify(&records(vec![], vec![]), &archives(vec![pinless], vec![]));
    let expected = Broken {
        name: "old-api".to_owned(),
        problem: Problem::ArchivePinsGone,
        repair: Some(Repair::Repair(name("old-api"))),
    };
    assert_eq!(health.archives, std::slice::from_ref(&expected));
    assert_eq!(health.workspaces, [expected]);
}

#[test]
fn a_retired_archive_whose_pin_is_there_is_finished_by_archiving_it() {
    let fixture = fixture();
    let commit = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let pinned = with_checkout(
        archive("old-api", '1', ArchiveState::Retired),
        &fixture.clone,
        commit.trim(),
    );
    git(
        &fixture.clone,
        &["update-ref", &pinned.checkouts[0].pin, commit.trim()],
    );
    let health = classify(&records(vec![], vec![]), &archives(vec![pinned], vec![]));
    assert_eq!(health.archives[0].problem, Problem::ArchiveUnfinished);
    assert_eq!(
        health.archives[0].repair,
        Some(Repair::Archive(name("old-api")))
    );
}

/// Returns a retired archive of `old-api` with the checkouts `app` and
/// `web`, both at the fixture's `HEAD`, whose pins lie in the fixture's
/// repository. With `both`, both pins are written; otherwise only the pin
/// of `app` is.
fn retired_with_two_checkouts(both: bool) -> (crate::testing::Fixture, Archive) {
    let fixture = fixture();
    let commit = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let mut retired = with_checkout(
        archive("old-api", '1', ArchiveState::Retired),
        &fixture.clone,
        commit.trim(),
    );
    let mut web = retired.checkouts[0].clone();
    web.folder = "web".to_owned();
    web.path = retired.path.join("web");
    web.pin = format!("refs/mxv/archives/{}/web/head", retired.id);
    retired.checkouts.push(web);
    let written = if both { 2 } else { 1 };
    for checkout in retired.checkouts.iter().take(written) {
        git(
            &fixture.clone,
            &["update-ref", &checkout.pin, commit.trim()],
        );
    }
    (fixture, retired)
}

#[test]
fn a_retired_archive_that_lost_one_of_two_head_pins_is_pins_gone() {
    let (_fixture, retired) = retired_with_two_checkouts(false);
    let health = classify(&records(vec![], vec![]), &archives(vec![retired], vec![]));
    assert_eq!(health.archives[0].problem, Problem::ArchivePinsGone);
}

#[test]
fn a_retired_archive_with_both_head_pins_is_finished_by_archiving_it() {
    let (_fixture, retired) = retired_with_two_checkouts(true);
    let health = classify(&records(vec![], vec![]), &archives(vec![retired], vec![]));
    assert_eq!(health.archives[0].problem, Problem::ArchiveUnfinished);
}

#[test]
fn a_finished_archive_beside_the_workspace_it_holds_is_a_restore_that_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let health = classify(
        &records(vec![workspace(dir.path(), "docs", '1', &["app"])], vec![]),
        &archives(vec![archive("docs", '1', ArchiveState::Archived)], vec![]),
    );
    let expected = Broken {
        name: "docs".to_owned(),
        problem: Problem::RestoreUnfinished,
        repair: Some(Repair::Repair(name("docs"))),
    };
    assert_eq!(health.archives, std::slice::from_ref(&expected));
    assert_eq!(health.workspaces, [expected]);
}

#[test]
fn a_finished_archive_beside_its_workspace_whose_directory_is_gone_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let docs = workspace(dir.path(), "docs", '1', &["app"]);
    fs::remove_dir_all(&docs.path).unwrap();
    let health = classify(
        &records(vec![docs], vec![]),
        &archives(vec![archive("docs", '1', ArchiveState::Archived)], vec![]),
    );
    assert!(health.archives.is_empty(), "{health:?}");
    assert_eq!(
        health.workspaces,
        [Broken {
            name: "docs".to_owned(),
            problem: Problem::CheckoutsGone,
            repair: Some(Repair::Remove(name("docs"))),
        }]
    );
}

#[test]
fn a_finished_archive_and_a_workspace_without_ids_are_not_a_restore_that_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let mut docs = workspace(dir.path(), "docs", '1', &["app"]);
    docs.id = None;
    let mut archived = archive("docs", '1', ArchiveState::Archived);
    archived.workspace_id = None;
    let health = classify(
        &records(vec![docs], vec![]),
        &archives(vec![archived], vec![]),
    );
    assert!(health.workspaces.is_empty(), "{health:?}");
    assert!(health.archives.is_empty(), "{health:?}");
}

#[test]
fn a_workspace_whose_checkout_directories_are_all_gone_is_repaired_by_removing_it() {
    let dir = tempfile::tempdir().unwrap();
    let triage = workspace(dir.path(), "triage", '1', &["api", "web"]);
    fs::remove_dir_all(dir.path().join("triage")).unwrap();
    let health = classify(&records(vec![triage], vec![]), &archives(vec![], vec![]));
    assert_eq!(
        health.workspaces,
        [Broken {
            name: "triage".to_owned(),
            problem: Problem::CheckoutsGone,
            repair: Some(Repair::Remove(name("triage"))),
        }]
    );
}

#[test]
fn a_workspace_that_mxv_new_left_creating_is_repaired_by_removing_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["api"]);
    triage.set_state(WorkspaceState::Creating);
    let health = classify(&records(vec![triage], vec![]), &archives(vec![], vec![]));
    assert_eq!(
        health.workspaces,
        [Broken {
            name: "triage".to_owned(),
            problem: Problem::CreateUnfinished,
            repair: Some(Repair::Remove(name("triage"))),
        }]
    );
}

#[test]
fn a_creating_workspace_whose_checkouts_are_gone_is_named_once_as_unfinished() {
    let dir = tempfile::tempdir().unwrap();
    let mut triage = workspace(dir.path(), "triage", '1', &["api"]);
    triage.set_state(WorkspaceState::Creating);
    fs::remove_dir_all(dir.path().join("triage")).unwrap();
    let health = classify(&records(vec![triage], vec![]), &archives(vec![], vec![]));
    assert_eq!(health.workspaces.len(), 1, "{health:?}");
    assert_eq!(health.workspaces[0].problem, Problem::CreateUnfinished);
}

#[test]
fn a_workspace_with_one_checkout_directory_left_is_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let triage = workspace(dir.path(), "triage", '1', &["api", "web"]);
    fs::remove_dir_all(dir.path().join("triage/web")).unwrap();
    let health = classify(&records(vec![triage], vec![]), &archives(vec![], vec![]));
    assert!(health.workspaces.is_empty(), "{health:?}");
}

#[test]
fn a_workspace_whose_root_is_gone_too_is_not_named_for_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("unmounted");
    let triage = workspace(&root, "triage", '1', &["app"]);
    fs::remove_dir_all(&root).unwrap();
    let health = classify(&records(vec![triage], vec![]), &archives(vec![], vec![]));
    assert!(health.workspaces.is_empty(), "{health:?}");
}

#[test]
fn a_bare_workspace_with_no_checkouts_is_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let bare = workspace(dir.path(), "notes", '1', &[]);
    let health = classify(&records(vec![bare], vec![]), &archives(vec![], vec![]));
    assert!(health.workspaces.is_empty(), "{health:?}");
}

#[test]
fn an_unreadable_record_is_named_by_its_file_and_moved_aside_by_hand() {
    let workspace_record = PathBuf::from("/state/mxv/workspaces/broken.json");
    let archive_record = PathBuf::from("/state/mxv/archives/gone/archive.json");
    let health = classify(
        &records(vec![], vec![corrupt(&workspace_record)]),
        &archives(vec![], vec![corrupt(&archive_record)]),
    );
    assert_eq!(
        health.workspaces,
        [Broken {
            name: "broken".to_owned(),
            problem: Problem::Unreadable {
                reason: corrupt(&workspace_record).to_string(),
            },
            repair: Some(Repair::MoveAside(workspace_record)),
        }]
    );
    assert_eq!(
        health.archives,
        [Broken {
            name: "gone".to_owned(),
            problem: Problem::Unreadable {
                reason: corrupt(&archive_record).to_string(),
            },
            repair: Some(Repair::MoveAside(archive_record)),
        }]
    );
}

#[test]
fn broken_records_are_listed_unreadable_first_and_then_in_name_order() {
    let dir = tempfile::tempdir().unwrap();
    let zeta = workspace(dir.path(), "zeta", '1', &["app"]);
    fs::remove_dir_all(dir.path().join("zeta")).unwrap();
    let health = classify(
        &records(
            vec![zeta],
            vec![corrupt(Path::new("/state/mxv/workspaces/broken.json"))],
        ),
        &archives(vec![archive("alpha", '2', ArchiveState::Retired)], vec![]),
    );
    let names: Vec<&str> = health
        .workspaces
        .iter()
        .map(|broken| broken.name.as_str())
        .collect();
    assert_eq!(names, ["broken", "alpha", "zeta"]);
}
