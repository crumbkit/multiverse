use clap::CommandFactory as _;
use multiverse::{Verdict, Workspace};

use super::row::{MOST_STEPS, Summary, SweepRow, SweepState, planned_before_new, steps};
use super::{Verdicts, decide};
use crate::caller::SWEPT_FIRST;
use crate::next::tests::lines;
use crate::question::results_tests::{check_steps, check_text};
use crate::units::Size;

fn row(name: &str, state: SweepState, reason: Option<&str>) -> SweepRow {
    SweepRow {
        name: name.to_owned(),
        state,
        freed: Size(0),
        reason: reason.map(str::to_owned),
        uncommitted: Vec::new(),
        warnings: Vec::new(),
        board_mounts: Vec::new(),
        mount_failures: Vec::new(),
    }
}

#[test]
fn a_sweep_has_a_step_for_a_failed_archive_and_none_that_undoes_the_sweep() {
    let rows = [
        row("one", SweepState::Archived, None),
        row("two", SweepState::Archived, Some("the disk is full")),
        row("three", SweepState::Kept, Some("it is not merged")),
        row("four", SweepState::AlreadyArchived, None),
        row("five", SweepState::WouldArchive, None),
    ];

    let steps = steps(&rows);

    check_steps(&steps);
    assert_eq!(lines(&steps), ["mxv archive --workspace two"]);
}

#[test]
fn a_sweep_of_more_failed_archives_than_it_has_steps_for_ends_with_the_list_of_the_archives() {
    for (count, more) in [(MOST_STEPS, false), (MOST_STEPS + 1, true)] {
        let rows: Vec<SweepRow> = (0..count)
            .map(|at| {
                row(
                    &format!("w{at}"),
                    SweepState::Archived,
                    Some("the disk is full"),
                )
            })
            .collect();
        let steps = steps(&rows);
        check_steps(&steps);
        assert_eq!(steps.len(), MOST_STEPS + usize::from(more));
        let last = lines(&steps).pop().unwrap();
        assert_eq!(last == "mxv list --archived --all", more, "{last}");
    }
}

#[test]
fn the_note_of_a_sweep_names_the_restore() {
    let summary = Summary {
        archived: 1,
        freed: 1,
        planned: false,
        restorable: vec![("own".to_owned(), 1)],
    };
    let line = summary.lines()[0].clone();
    assert_eq!(
        line,
        "mxv archived the workspace own and freed 1 B; `mxv restore own` brings it back."
    );
    check_text(&line);
}

/// Returns the summary of a dry run that would archive each of `rows` in the
/// state [`SweepState::WouldArchive`].
fn planned(rows: &[SweepRow]) -> Summary {
    let would = rows
        .iter()
        .filter(|row| row.state == SweepState::WouldArchive);
    Summary {
        archived: would.clone().count(),
        freed: would.map(|row| row.freed.0).sum(),
        planned: true,
        restorable: Vec::new(),
    }
}

#[test]
fn a_dry_run_of_new_names_one_workspace_that_it_would_archive_as_one() {
    let rows = [
        SweepRow {
            freed: Size(2048),
            ..row("own", SweepState::WouldArchive, None)
        },
        row("open", SweepState::Kept, Some("it is not merged")),
    ];

    let lines = planned_before_new(&rows, &planned(&rows), 0);

    assert_eq!(
        lines,
        [
            "mxv would first archive the merged workspace own, which frees 2.0 KiB and deletes its docker volumes with the data in them.",
            "mxv would archive 1 workspace and would free 2.0 KiB.",
            "With --no-sweep, mxv new leaves it as it is.",
        ]
    );
    for line in &lines {
        check_text(line);
    }
}

#[test]
fn a_dry_run_of_new_counts_the_workspaces_that_it_had_no_time_to_check() {
    let none = planned(&[]);
    assert_eq!(planned_before_new(&[], &none, 0), [""; 0]);
    assert_eq!(
        planned_before_new(&[], &none, 1),
        [
            "mxv ran out of time to check 1 workspace, and the run without --dry-run may archive it too.",
            "With --no-sweep, mxv new leaves it as it is.",
        ]
    );

    let rows = [row("own", SweepState::WouldArchive, None)];
    let lines = planned_before_new(&rows, &planned(&rows), 2);
    assert_eq!(
        lines[2..],
        [
            "mxv ran out of time to check 2 workspaces, and the run without --dry-run may archive those too.",
            "With --no-sweep, mxv new leaves them as they are.",
        ]
    );
    for line in &lines {
        check_text(line);
    }
}

/// Returns the live workspace `name`, which has no checkout. Only a store
/// moves a workspace on from its first state, so the function reads a record
/// that says it is live.
fn live(name: &str) -> Workspace {
    let new = Workspace::new(name.parse().unwrap(), format!("/w/{name}").into(), vec![]);
    let mut record = serde_json::to_value(new).unwrap();
    record["state"] = "live".into();
    serde_json::from_value(record).unwrap()
}

#[test]
fn the_sweep_before_new_starts_no_decision_once_its_time_has_passed() {
    let workspaces = ["one", "own", "two", "three"].map(live);
    let decided = std::cell::RefCell::new(Vec::new());

    let Verdicts { found, unchecked } = decide(
        workspaces.to_vec(),
        Some("own"),
        || !decided.borrow().is_empty(),
        |workspace| {
            decided.borrow_mut().push(workspace.name.to_string());
            Verdict::Merged
        },
    );

    assert_eq!(*decided.borrow(), ["one"]);
    assert_eq!(unchecked, 2);
    let merged: Vec<String> = found
        .iter()
        .filter(|(_, verdict)| *verdict == Verdict::Merged)
        .map(|(workspace, _)| workspace.name.to_string())
        .collect();
    assert_eq!(merged, ["one"]);
    assert_eq!(found.len(), 4);
}

#[test]
fn the_help_of_new_says_what_the_sweep_before_it_deletes_in_the_words_of_its_retry() {
    let mut command = crate::Cli::command();
    let new = command.find_subcommand_mut("new").unwrap();
    let help = new.render_long_help().to_string();
    // The help starts a sentence with these words, so its first letter is a
    // capital.
    assert!(help.contains(&SWEPT_FIRST[1..]), "{help}");
    assert!(help.contains("Archive no merged workspace first"), "{help}");
}
