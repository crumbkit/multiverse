use std::path::PathBuf;

use crumbkit::{Recovery, Then};
use multiverse::health::{Problem, Repair};

use super::{Next, of_empty, of_problem, reclaimed};
use crate::calls::line;
use crate::question::results_tests::check_steps;
use crate::rows::tests::every_problem;

/// Returns the steps of `problem` of the records of `own`.
fn steps(problem: &Problem, lost: &[PathBuf], retired: bool) -> Vec<Next> {
    let repair = Repair::MoveAside("/s/own`.json".into());
    of_problem("own", problem, Some(&repair), lost, retired)
}

/// Returns the command lines of `steps`, a person's after `person: `.
pub(crate) fn lines(steps: &[Next]) -> Vec<String> {
    steps
        .iter()
        .map(|next| match &next.step {
            Recovery::Run(call)
            | Recovery::After {
                then: Then::Run(call),
                ..
            } => line(call),
            Recovery::After {
                then: Then::Terminal(call),
                ..
            } => format!("person: {}", line(call)),
            Recovery::Hint(_) => String::new(),
            other @ (Recovery::Retry
            | Recovery::Terminal(_)
            | Recovery::Program { .. }
            | Recovery::None { .. }
            | Recovery::After { .. }
            | _) => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn an_agent_can_take_each_step_of_every_broken_record_without_losing_work() {
    let gone = [PathBuf::from("/m/`app`.git")];
    for problem in every_problem() {
        for lost in [&[][..], &gone] {
            for retired in [false, true] {
                let steps = steps(&problem, lost, retired);
                assert!(!steps.is_empty(), "{problem:?}");
                check_steps(&steps);
            }
        }
    }
    check_steps(&[of_empty()]);
    check_steps(&[reclaimed("own", true)]);
    check_steps(&[reclaimed("own", false)]);
}

#[test]
fn a_mirror_that_is_gone_goes_back_before_the_command_that_needs_its_pins() {
    let gone = [PathBuf::from("/m/app.git")];
    let steps_of = |problem| steps(&problem, &gone, true);
    let pins = steps_of(Problem::ArchivePinsGone);
    assert_eq!(
        lines(&pins),
        ["mxv archive --workspace own", "mxv repair own"]
    );
    for steps in [
        pins,
        steps_of(Problem::ArchiveBesideNewerWorkspace),
        steps_of(Problem::RenameUnfinished),
    ] {
        let Recovery::After { repair, .. } = &steps[0].step else {
            panic!("{steps:?}");
        };
        assert!(repair.starts_with("put \"/m/app.git\" back"), "{repair}");
    }
}

#[test]
fn the_units_that_reclaim_stopped_wait_for_a_manifest_that_mxv_can_use() {
    for usable in [false, true] {
        let next = reclaimed("own", usable);
        assert_eq!(
            lines(std::slice::from_ref(&next)),
            ["mxv up --workspace own"]
        );
        if usable {
            assert!(matches!(next.step, Recovery::Run(_)), "{next:?}");
        } else {
            let Recovery::After { repair, .. } = next.step else {
                panic!("{next:?}");
            };
            assert!(repair.starts_with("make the workspace's manifest"));
        }
    }
}
