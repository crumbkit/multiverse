use multiverse::Workspace;

use super::row::{MOST_STEPS, Summary, SweepRow, SweepState, steps};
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

/// Returns the live workspace `name` of clones, which has no checkout. Only a
/// store moves a workspace on from its first state, so the function reads a
/// record that says it is live.
pub(crate) fn live(name: &str) -> Workspace {
    let new = Workspace::new(name.parse().unwrap(), format!("/w/{name}").into(), vec![]);
    let mut record = serde_json::to_value(new).unwrap();
    record["state"] = "live".into();
    serde_json::from_value(record).unwrap()
}
