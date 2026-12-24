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

/// Returns the removal of `reading-list` whose docker volume is in use, as
/// docker refuses it.
fn volumes_in_use() -> RemoveUnfinished {
    RemoveUnfinished {
        name: "reading-list".to_owned(),
        step: RemovalStep::Volumes,
        left: Leftovers {
            run_files: None,
            phase: Vec::new(),
            volumes: vec!["mxv-7f3c-db".to_owned()],
            services: Some(SERVICES.into()),
        },
        error: Error::DockerFailed {
            operation: "volume rm".to_owned(),
            container: None,
            message: String::new(),
            docker_line: Some("remove mxv-7f3c-db: volume is in use".to_owned()),
        },
        archive: None,
    }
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
/// what remains, without docker volumes and run files, with each and with
/// both.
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
    for containers_ran in [false, true] {
        for in_the_way in [false, true] {
            archives.push(Some(HoldingArchive::Finished {
                containers_ran,
                in_the_way,
            }));
        }
    }
    let mut cases = Vec::new();
    for archive in archives {
        for volumes in [Vec::new(), vec!["mxv-7f3c-db".to_owned()]] {
            for run_files in [None, Some(PathBuf::from("/state/runs/reading-list"))] {
                let failed = volumes_in_use();
                cases.push(RemoveUnfinished {
                    archive: archive.and_then(holding),
                    left: Leftovers {
                        run_files,
                        volumes: volumes.clone(),
                        ..failed.left
                    },
                    ..failed
                });
            }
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
            volumes: Vec::new(),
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
            ". Its run files and its service data at \"{SERVICES}\", which holds the PostgreSQL cluster and its secret, remain until a repair deletes them. That repair keeps docker data volumes, lists everything else that no record names, including what other removed workspaces left, and deletes it after you confirm, except that it keeps each archive that a repair moved aside and what that archive holds; with `--dry-run` it only lists"
        )),
        "{text}"
    );
    assert_eq!(
        failure.recovery(),
        Recovery::Run(Call::new(&["repair"]).flag("orphans").flag(super::DRY_RUN))
    );
}

#[test]
fn an_unfinished_removal_whose_volumes_remain_adds_delete_volumes() {
    for step in [RemovalStep::RunFiles, RemovalStep::Volumes] {
        let failure = RemoveUnfinished {
            step,
            ..volumes_in_use()
        };

        assert_eq!(
            failure.recovery(),
            Recovery::Run(
                Call::new(&["repair"])
                    .flag("orphans")
                    .flag("delete_volumes")
                    .flag(super::DRY_RUN)
            ),
            "{step:?}"
        );
    }
}

#[test]
fn an_unfinished_removal_whose_volumes_are_gone_leaves_delete_volumes_out() {
    let failure = unwritable(
        RemovalStep::ServiceData,
        Leftovers {
            run_files: None,
            phase: Vec::new(),
            volumes: Vec::new(),
            services: Some(SERVICES.into()),
        },
    );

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
        text.contains(&format!(". Its service data at \"{SERVICES}\", which")),
        "{text}"
    );
    assert!(!text.contains("docker volumes"), "{text}");
    assert!(
        text.contains(", remains until a repair deletes it. "),
        "{text}"
    );
}

#[test]
fn an_unfinished_removal_that_leaves_everything_names_each_in_the_order_of_the_steps() {
    let failure = RemoveUnfinished {
        step: RemovalStep::RunFiles,
        left: Leftovers {
            run_files: Some("/state/runs/reading-list".into()),
            ..volumes_in_use().left
        },
        ..volumes_in_use()
    };

    let text = failure.to_string();
    assert!(
        text.contains(". Its run files, its docker volumes and its service data at "),
        "{text}"
    );
}

#[test]
fn a_cause_that_ends_its_own_sentence_gets_no_second_full_stop() {
    let failure = RemoveUnfinished {
        error: Error::DockerUnavailable {
            message: String::new(),
            docker_line: Some("Is the docker daemon running?".to_owned()),
        },
        ..volumes_in_use()
    };

    let text = failure.to_string();
    assert!(text.contains("running?\". Its docker volumes"), "{text}");
}

#[test]
fn a_removal_that_left_no_volumes_gets_no_delete_volumes() {
    for failure in cases() {
        let mut steps = failure.alternatives();
        steps.push(failure.recovery());
        let text = format!("{failure}{steps:?}");
        assert_eq!(
            text.contains("delete_volumes"),
            !failure.left.volumes.is_empty(),
            "{text}"
        );
    }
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
        ..volumes_in_use()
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
            ..volumes_in_use().left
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
    let beside = |containers_ran| RemoveUnfinished {
        archive: holding(HoldingArchive::Finished {
            containers_ran,
            in_the_way: false,
        }),
        ..volumes_in_use()
    };
    snapbox::assert_data_eq!(
        printed(&beside(true), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-archived.txt": Text].raw()
    );
    snapbox::assert_data_eq!(
        printed(&beside(false), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-archived-volumes.txt": Text]
            .raw()
    );
    let run_files = RemoveUnfinished {
        step: RemovalStep::RunFiles,
        left: Leftovers {
            run_files: Some("/state/runs/reading-list".into()),
            ..volumes_in_use().left
        },
        ..beside(true)
    };
    snapbox::assert_data_eq!(
        printed(&run_files, false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished-archived-run-files.txt": Text]
            .raw()
    );
}

#[test]
fn the_commands_for_a_retiring_archive_say_that_the_second_keeps_docker_data_volumes() {
    let failure = RemoveUnfinished {
        archive: holding(HoldingArchive::Stopped(StoppedArchive {
            finisher: Finisher::Repair,
            same: true,
        })),
        ..volumes_in_use()
    };
    let steps = failure.alternatives();

    let text = format!("{:?}", steps[0]);
    assert!(text.contains("keeps docker data volumes"), "{text}");
    let text = format!("{:?}", steps[1]);
    assert!(text.contains("delete_volumes"), "{text}");
    assert!(!text.contains("keeps docker data volumes"), "{text}");
}

#[test]
fn an_unfinished_removal_prints_its_leftovers_its_code_and_its_recovery() {
    snapbox::assert_data_eq!(
        printed(&volumes_in_use(), false),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished.txt": Text].raw()
    );
    snapbox::assert_data_eq!(
        printed(&volumes_in_use(), true),
        snapbox::file!["../../../tests/golden/failures/remove-unfinished.json": Text].raw()
    );
}

#[test]
fn an_unfinished_removal_names_the_mysql_databases_that_remain() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("mysql")).unwrap();
    let mut failure = volumes_in_use();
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
    let mut failure = volumes_in_use();
    failure.left.services = Some(dir.path().to_path_buf());
    let text = failure.to_string();
    assert!(
        text.contains("which holds the PostgreSQL cluster and its secret"),
        "{text}"
    );
    assert!(!text.contains("MySQL"), "{text}");
}
