use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use phase::WorkspaceId;

use super::{Broken, Health, Problem, Rebuilt, Repair, rebuilt, same_workspace};
use crate::archive::{ARCHIVE_VERSION, Archive, ArchiveId, ArchiveRecords, ArchiveState};
use crate::error::Error;
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::record::{Checkout, Workspace, WorkspaceState};
use crate::store::Records;
use crate::testing::unmade_clone;

/// Classifies `records` and `archives`.
fn classify(records: &Records, archives: &ArchiveRecords) -> Health {
    super::classify(&Git, records, archives)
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
        version: ARCHIVE_VERSION,
        id: archive_id(digit),
        state,
        time: 0,
        name: name(text),
        workspace_id: Some(id(digit)),
        path: PathBuf::from("/home/agent/mxv").join(text),
        ports: BTreeMap::new(),
        pinned: false,
        containers_ran: false,
        checkouts: Vec::new(),
        lost: Vec::new(),
        manifest: None,
        manifest_mode: None,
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
fn a_creating_workspace_is_unfinished_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let mut creating = workspace(dir.path(), "triage", '1', &["app"]);
    creating.set_state(WorkspaceState::Creating);
    let health = classify(&records(vec![creating], vec![]), &archives(vec![], vec![]));
    assert_eq!(
        health.workspaces,
        [Broken {
            name: "triage".to_owned(),
            problem: Problem::CreateUnfinished,
            repair: Some(Repair::Remove(name("triage"))),
        }]
    );
    assert!(health.archives.is_empty());
}

#[test]
fn a_workspace_whose_checkouts_are_all_gone_is_checkouts_gone() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path(), "triage", '1', &["app"]);
    fs::remove_dir_all(&ws.checkouts[0].path).unwrap();
    let health = classify(&records(vec![ws], vec![]), &archives(vec![], vec![]));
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
fn unreadable_workspace_and_archive_records_offer_move_aside() {
    let dir = tempfile::tempdir().unwrap();
    let ws_path = dir.path().join("workspaces/broken.json");
    let arch_path = dir.path().join("archives/old/archive.json");
    let health = classify(
        &records(vec![], vec![corrupt(&ws_path)]),
        &archives(vec![], vec![corrupt(&arch_path)]),
    );
    assert_eq!(health.workspaces.len(), 1);
    assert_eq!(health.workspaces[0].name, "broken");
    assert!(matches!(
        health.workspaces[0].problem,
        Problem::Unreadable { .. }
    ));
    assert_eq!(
        health.workspaces[0].repair,
        Some(Repair::MoveAside(ws_path))
    );

    assert_eq!(health.archives.len(), 1);
    assert_eq!(health.archives[0].name, "old");
    assert!(matches!(
        health.archives[0].problem,
        Problem::Unreadable { .. }
    ));
    assert_eq!(
        health.archives[0].repair,
        Some(Repair::MoveAside(arch_path))
    );
}

#[test]
fn rebuilt_and_same_workspace_match_on_stable_id_and_directories() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path(), "triage", '1', &["app"]);
    let same = archive("triage", '1', ArchiveState::Archived);
    let other = archive("triage", '2', ArchiveState::Archived);

    assert!(same_workspace(&same, &ws));
    assert!(!same_workspace(&other, &ws));
    assert_eq!(rebuilt(&same, &ws), Rebuilt::Whole);
    assert_eq!(rebuilt(&other, &ws), Rebuilt::Unrelated);

    fs::remove_dir_all(&ws.checkouts[0].path).unwrap();
    assert_eq!(rebuilt(&same, &ws), Rebuilt::Partly);
}
