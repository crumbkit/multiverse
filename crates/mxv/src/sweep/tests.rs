use super::{MOST_STEPS, Summary, SweepRow, SweepState, steps};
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
fn a_sweep_gives_the_command_that_finishes_a_failed_archive_before_those_that_restore() {
    let rows = [
        row("one", SweepState::Archived, None),
        row("two", SweepState::Archived, Some("the disk is full")),
        row("three", SweepState::Kept, Some("it is not merged")),
        row("four", SweepState::AlreadyArchived, None),
        row("five", SweepState::WouldArchive, None),
    ];

    let steps = steps(&rows);

    check_steps(&steps);
    assert_eq!(
        lines(&steps),
        ["mxv archive --workspace two", "mxv restore one"]
    );
}

#[test]
fn a_sweep_of_more_rows_than_it_has_steps_for_ends_with_the_list_of_the_archives() {
    for (count, more) in [(MOST_STEPS, false), (MOST_STEPS + 1, true)] {
        let rows: Vec<SweepRow> = (0..count)
            .map(|at| row(&format!("w{at}"), SweepState::Archived, None))
            .collect();
        let steps = steps(&rows);
        check_steps(&steps);
        assert_eq!(steps.len(), MOST_STEPS + usize::from(more));
        let last = lines(&steps).pop().unwrap();
        assert_eq!(last == "mxv list --archived", more, "{last}");
    }
}

#[test]
fn the_note_of_mxv_new_names_the_restore_and_that_of_a_sweep_leaves_it_to_the_steps() {
    let summary = Summary {
        archived: 1,
        freed: 1,
        planned: false,
        restorable: vec![("own".to_owned(), 1)],
    };
    let line = |named| summary.lines(named)[0].clone();
    assert_eq!(
        line(true),
        "mxv archived the workspace own and freed 1 B; `mxv restore own` brings it back."
    );
    assert_eq!(line(false), "mxv archived the workspace own and freed 1 B.");
    check_text(&line(true));
}
