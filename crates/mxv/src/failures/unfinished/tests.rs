use std::path::PathBuf;

use clap::CommandFactory as _;
use crumbkit::{Call, DryRun, Failure as _, Recovery, Run, Sink, ViewFlags};
use multiverse::{Error, Leftovers, RemovalStep};

use super::{HoldingArchive, REMOVE_UNFINISHED, RemoveUnfinished, StoppedArchive};
use crate::archive::failure::Finisher;
use crate::cli::{Cli, TOOL};

/// Where the fixture's service data is.
const SERVICES: &str = "/home/agent/.local/share/mxv/services/7f3c0123456789abcdef0123456789ab";

/// Returns `archive` with the directory of `reading-list`.
fn holding(archive: HoldingArchive) -> Option<(HoldingArchive, PathBuf)> {
    Some((archive, "/home/agent/work/reading-list".into()))
}

/// Returns the removal of `reading-list` that failed while deleting its
/// service data.
fn service_data_unwritable() -> RemoveUnfinished {
    unwritable(
        RemovalStep::ServiceData,
        Leftovers {
            run_files: None,
            phase: Vec::new(),
            services: Some(SERVICES.into()),
        },
    )
}

/// Returns the removal of `reading-list` that failed at `step` for a file
/// that mxv cannot delete, with `left` remaining.
fn unwritable(step: RemovalStep, left: Leftovers) -> RemoveUnfinished {
    RemoveUnfinished {
        name: "reading-list".to_owned(),
        step,
        left,
        error: Error::Unwritable {
            path: "/state/locked".into(),
            source: std::io::Error::other("permission denied"),
        },
        archive: None,
    }
}

/// Returns a removal that did not finish for each archive that can hold back
/// what remains, with and without run files.
pub(crate) fn cases() -> Vec<RemoveUnfinished> {
    let mut archives = vec![None];
    for finisher in [Finisher::Archive, Finisher::Repair] {
        for same in [false, true] {
            archives.push(Some(HoldingArchive::Stopped(StoppedArchive {
                finisher,
                same,
            })));
        }
    }
    for in_the_way in [false, true] {
        archives.push(Some(HoldingArchive::Finished { in_the_way }));
    }
    let mut cases = Vec::new();
    for archive in archives {
        for run_files in [None, Some(PathBuf::from("/state/runs/reading-list"))] {
            let failed = service_data_unwritable();
            cases.push(RemoveUnfinished {
                archive: archive.and_then(holding),
                left: Leftovers {
                    run_files,
                    ..failed.left
                },
                ..failed
            });
        }
    }
    cases
}

/// Returns what mxv prints on standard error for `failure`, or on either
/// stream with `--json`.
fn printed(failure: &RemoveUnfinished, json: bool) -> String {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut sink = Sink::new(&mut out, &mut err);
    let mut run = Run::new_to(
        &mut sink,
        ViewFlags::new().json(json),
        DryRun::default(),
        Cli::command(),
        &TOOL,
        ["mxv", "remove", "reading-list", "--yes"],
    )
    .unwrap();
    run.print_failure(&mut sink, failure);
    out.extend(err);
    String::from_utf8(out).unwrap()
}

#[test]
fn an_unfinished_removal_fails_with_remove_unfinished_and_runs_repair_orphans() {
    let failure = unwritable(
        RemovalStep::RunFiles,
        Leftovers {
            run_files: Some("/state/runs/reading-list".into()),
            phase: Vec::new(),
            services: Some(SERVICES.into()),
        },
    );

    assert_eq!(failure.code(), REMOVE_UNFINISHED);
    let text = failure.to_string();
    assert!(
        text.starts_with(
            "mxv removed the workspace reading-list's record and checkouts, then could not delete its run files: "
        ),
        "{text}"
    );
    assert!(
        text.ends_with(&format!(
            ". Its run files and its service data at \"{SERVICES}\" remain until a repair deletes them. That repair lists everything that no record names, including what other removed workspaces left, and deletes it after you confirm, except that it keeps each archive that a repair moved aside and what that archive holds; with `--dry-run` it only lists"
        )),
        "{text}"
    );
    assert_eq!(
        failure.recovery(),
        Recovery::Run(Call::new(&["repair"]).flag("orphans").flag(super::DRY_RUN))
    );
}

#[test]
fn an_unfinished_removal_of_service_data_names_service_data() {
    let failure = service_data_unwritable();

    assert_eq!(
        failure.recovery(),
        Recovery::Run(Call::new(&["repair"]).flag("orphans").flag(super::DRY_RUN))
    );
    let text = failure.to_string();
    assert!(
        text.contains("could not delete its service data: "),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            ". Its service data at \"{SERVICES}\" remains until a repair deletes it. "
        )),
        "{text}"
    );
}

#[test]
fn the_first_step_beside_an_archive_deletes_nothing_that_a_person_made() {
    for failure in cases() {
        let deletes = format!("{:?}", failure.recovery()).contains("remove");
        assert!(!deletes, "{failure:?}");
        let Some((HoldingArchive::Finished { .. }, _)) = &failure.archive else {
            continue;
        };
        assert!(
            format!("{:?}", failure.recovery()).contains("--dry-run"),
            "{failure:?}"
        );
    }
}

#[test]
fn an_unfinished_removal_beside_a_stopped_archive_prints_the_commands_in_order() {
    let beside = |finisher, same| RemoveUnfinished {
        archive: holding(HoldingArchive::Stopped(StoppedArchive { finisher, same })),
        ..service_data_unwritable()
    };
    snapbox::assert_data_eq!(
        printed(&beside(Finisher::Repair, true), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-retiring.txt": Text].raw()
    );
    snapbox::assert_data_eq!(
        printed(&beside(Finisher::Archive, true), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-retired.txt": Text].raw()
    );
    let older = |finisher| RemoveUnfinished {
        step: RemovalStep::RunFiles,
        left: Leftovers {
            run_files: Some("/state/runs/reading-list".into()),
            ..service_data_unwritable().left
        },
        ..beside(finisher, false)
    };
    snapbox::assert_data_eq!(
        printed(&older(Finisher::Repair), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-older-retiring.txt": Text]
            .raw()
    );
    snapbox::assert_data_eq!(
        printed(&older(Finisher::Archive), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-older-retired.txt": Text]
            .raw()
    );
}

#[test]
fn an_unfinished_removal_beside_a_finished_archive_prints_the_removal_of_that_archive() {
    let beside = RemoveUnfinished {
        archive: holding(HoldingArchive::Finished { in_the_way: false }),
        ..service_data_unwritable()
    };
    snapbox::assert_data_eq!(
        printed(&beside, false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-archived.txt": Text].raw()
    );
    let run_files = RemoveUnfinished {
        step: RemovalStep::RunFiles,
        left: Leftovers {
            run_files: Some("/state/runs/reading-list".into()),
            ..service_data_unwritable().left
        },
        ..beside
    };
    snapbox::assert_data_eq!(
        printed(&run_files, false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-archived-run-files.txt": Text]
            .raw()
    );
}

#[test]
fn an_unfinished_removal_prints_its_leftovers_its_code_and_its_recovery() {
    snapbox::assert_data_eq!(
        printed(&service_data_unwritable(), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished.txt": Text].raw()
    );
    snapbox::assert_data_eq!(
        printed(&service_data_unwritable(), true),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished.json": Text].raw()
    );
}

#[test]
fn an_unfinished_removal_names_the_mysql_databases_that_remain() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("mysql")).unwrap();
    let mut failure = service_data_unwritable();
    failure.left.services = Some(dir.path().to_path_buf());
    let text = failure.to_string();
    assert!(
        text.contains("which holds the MySQL databases and their secret"),
        "{text}"
    );
    std::fs::create_dir(dir.path().join("postgres")).unwrap();
    let text = failure.to_string();
    assert!(
        text.contains("which holds the PostgreSQL cluster, the MySQL databases and their secret"),
        "{text}"
    );
}

#[test]
fn an_unfinished_removal_without_mysql_data_keeps_its_words() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("postgres")).unwrap();
    let mut failure = service_data_unwritable();
    failure.left.services = Some(dir.path().to_path_buf());
    let text = failure.to_string();
    assert!(
        text.contains("which holds the PostgreSQL cluster and its secret"),
        "{text}"
    );
    assert!(!text.contains("MySQL"), "{text}");
}
