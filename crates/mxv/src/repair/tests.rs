use multiverse::health::Repair;

use super::orphans::{OrphanRow, OrphanRowKind, OrphanState};
use super::result::{RepairResult, RepairState};
use crate::question::results_tests::check_text;
use crate::units::Size;

/// The id of the workspace that each row is about.
const ID: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// Returns the row of an item of `kind` that a dry run would delete, with
/// `paths` and the docker volumes `volumes`.
fn row(kind: OrphanRowKind, paths: &[&str], volumes: &[&str]) -> OrphanRow {
    let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
    OrphanRow {
        kind,
        path: (paths.iter().chain(volumes).next()).map_or_else(String::new, |&at| at.to_owned()),
        paths: owned(paths),
        name: Some("triage".to_owned()),
        id: Some(ID.to_owned()),
        state: OrphanState::WouldDelete,
        size: Size(4096),
        reasons: Vec::new(),
        deleted: Vec::new(),
        volumes: owned(volumes),
    }
}

#[test]
fn an_item_with_one_path_is_one_sentence_for_each_kind() {
    for (kind, what) in [
        (
            OrphanRowKind::RunFiles,
            "the run files of triage, which no workspace has".to_owned(),
        ),
        (
            OrphanRowKind::RunRecord,
            format!(
                "phase's run record and logs of the workspace id {ID}, which no record holds"
            ),
        ),
        (
            OrphanRowKind::ServiceData,
            format!("the service data of the workspace id {ID}, which no record holds"),
        ),
        (
            OrphanRowKind::MovedAside,
            "an archive that mxv repair moved aside because its pins were gone, with its ignored files".to_owned(),
        ),
        (
            OrphanRowKind::IgnoredFiles,
            "the ignored files of an archive that no record names".to_owned(),
        ),
        (
            OrphanRowKind::Unrecorded,
            "a directory of the archives without its own record".to_owned(),
        ),
    ] {
        assert_eq!(
            row(kind, &["/s/item"], &[]).to_string(),
            format!("mxv would delete \"/s/item\" (4.0 KiB), {what}.")
        );
    }
}

#[test]
fn an_item_with_several_paths_lists_each_on_its_own_line() {
    assert_eq!(
        row(OrphanRowKind::RunRecord, &["/s/run.json", "/s/logs"], &[]).to_string(),
        format!(
            "mxv would delete phase's run record and logs of the workspace id {ID} (4.0 KiB), which no record holds:\n  \"/s/run.json\"\n  \"/s/logs\""
        )
    );
    assert_eq!(
        row(OrphanRowKind::MovedAside, &["/s/.docs", "/d/docs"], &[]).to_string(),
        "mxv would delete an archive that mxv repair moved aside because its pins were gone (4.0 KiB), with its ignored files:\n  \"/s/.docs\"\n  \"/d/docs\""
    );
}

#[test]
fn an_item_with_docker_volumes_lists_each_on_its_own_line() {
    assert_eq!(
        row(OrphanRowKind::RunRecord, &["/s/logs"], &["p.a", "p.b"]).to_string(),
        format!(
            "mxv would delete phase's run record and logs of the workspace id {ID} (4.0 KiB), which no record holds, with its docker volumes and the data in them:\n  \"/s/logs\"\n  docker volume \"p.a\"\n  docker volume \"p.b\""
        )
    );
    assert_eq!(
        row(OrphanRowKind::RunRecord, &[], &["p.a", "p.b"]).to_string(),
        format!(
            "mxv would delete the docker volumes of the workspace id {ID}, which no record holds, and the data in them:\n  docker volume \"p.a\"\n  docker volume \"p.b\""
        )
    );
    assert_eq!(
        row(OrphanRowKind::RunRecord, &[], &["p.a"]).to_string(),
        format!(
            "mxv would delete the docker volume of the workspace id {ID}, which no record holds, and the data in it:\n  docker volume \"p.a\""
        )
    );
}

#[test]
fn a_list_of_many_volumes_is_never_shortened() {
    let names: Vec<String> = (0..200).map(|index| format!("p.v{index}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let shown = row(OrphanRowKind::RunRecord, &[], &names).to_string();
    for name in names {
        assert!(
            shown
                .lines()
                .any(|line| line == format!("  docker volume \"{name}\"")),
            "{name}: {shown}"
        );
    }
}

#[test]
fn each_state_of_a_listed_item_gives_its_reason_before_the_list() {
    let shown = |state, deleted: &[&str]| {
        OrphanRow {
            state,
            reasons: vec!["it broke".to_owned()],
            deleted: deleted.iter().map(|&path| path.to_owned()).collect(),
            ..row(OrphanRowKind::MovedAside, &["/s/.docs", "/d/docs"], &[])
        }
        .to_string()
    };
    let what = "an archive that mxv repair moved aside because its pins were gone (4.0 KiB), with its ignored files";
    let list = ":\n  \"/s/.docs\"\n  \"/d/docs\"";
    assert_eq!(
        shown(OrphanState::Deleted, &[]),
        format!("mxv deleted {what}{list}")
    );
    assert_eq!(
        shown(OrphanState::Kept, &[]),
        format!("mxv kept {what}, because it broke{list}")
    );
    assert_eq!(
        shown(OrphanState::PartlyDeleted, &[]),
        format!(
            "mxv began to delete {what}, and stopped, because it broke. Part of it may be gone{list}"
        )
    );
    assert_eq!(
        shown(OrphanState::PartlyDeleted, &["/s/.docs"]),
        format!("mxv deleted \"/s/.docs\" of {what}, and then stopped, because it broke{list}")
    );
}

#[test]
fn the_json_row_lists_every_path() {
    let row = row(
        OrphanRowKind::RunRecord,
        &["/s/run.json", "/s/logs"],
        &["p.a"],
    );
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["path"], "/s/run.json");
    assert_eq!(json["paths"], serde_json::json!(["/s/run.json", "/s/logs"]));
    assert_eq!(json["volumes"], serde_json::json!(["p.a"]));
}

/// A name with a line separator, a format character, an escape sequence and
/// a line feed, as a repository or a stray file can choose it.
const NAME: &str = "a\u{2028}b\u{200b}c\u{1b}[2Kd\ne";

/// Reports whether a line of `text` holds a character that
/// `multiverse::printable` escapes.
fn raw(text: &str) -> bool {
    text.split('\n')
        .any(|line| line != multiverse::printable(line))
}

#[test]
fn a_repair_prints_each_name_that_it_did_not_choose_escaped() {
    let orphans = || {
        let mut orphan = row(OrphanRowKind::RunRecord, &[NAME, NAME], &[NAME]);
        orphan.state = OrphanState::PartlyDeleted;
        orphan.reasons = vec![NAME.to_owned()];
        orphan.deleted = vec![NAME.to_owned()];
        vec![orphan, row(OrphanRowKind::RunFiles, &[NAME], &[])]
    };
    for state in [
        RepairState::Unchanged,
        RepairState::Swept,
        RepairState::MovedAside,
        RepairState::Finished,
        RepairState::Undone,
    ] {
        let result = RepairResult {
            name: Some(NAME.to_owned()),
            state,
            older: Some(NAME.to_owned()),
            archive: Some(NAME.to_owned()),
            kept: vec![NAME.to_owned(), NAME.to_owned()],
            repair: Some(NAME.to_owned()),
            other: None,
            directory: Some(NAME.to_owned()),
            pins: Vec::new(),
            orphans: orphans(),
            warnings: vec![NAME.to_owned()],
        };

        let text = result.to_string();

        assert!(!raw(&text), "{text}");
    }
}

/// Returns the result of a repair of `own` in `state`, which leaves `other` to
/// another command.
fn repaired(state: RepairState, other: Option<Repair>) -> RepairResult {
    RepairResult {
        other,
        older: Some("own".to_owned()),
        archive: Some("own-2026-11-02".to_owned()),
        kept: vec!["/s/.own".to_owned()],
        directory: Some("/w/own".to_owned()),
        ..RepairResult::new(&"own".parse().unwrap(), state)
    }
}

#[test]
fn an_agent_can_run_each_command_that_a_repair_names_without_losing_work() {
    for state in [
        RepairState::Unchanged,
        RepairState::MovedAside,
        RepairState::WouldMoveAside,
        RepairState::Finished,
        RepairState::WouldFinish,
        RepairState::Deleted,
        RepairState::WouldDelete,
        RepairState::Undone,
        RepairState::WouldUndo,
        RepairState::Abandoned,
        RepairState::WouldAbandon,
    ] {
        check_text(&repaired(state, None).to_string());
    }
    let name = || "own".parse().unwrap();
    for other in [
        Repair::Archive(name()),
        Repair::Remove(name()),
        Repair::Repair(name()),
        Repair::MoveAside("/s/own.json".into()),
    ] {
        check_text(&repaired(RepairState::Unchanged, Some(other)).to_string());
    }
}

#[test]
fn a_dry_run_of_an_undone_restore_says_what_the_repair_would_delete() {
    let text = repaired(RepairState::WouldUndo, None).to_string();
    assert!(
        text.contains("it would delete what the restore had made"),
        "{text}"
    );
    assert!(
        text.ends_with("`mxv restore own` then brings the workspace back."),
        "{text}"
    );
}
