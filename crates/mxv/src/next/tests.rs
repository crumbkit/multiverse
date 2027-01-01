use crumbkit::{Recovery, Then};
use multiverse::health::{Problem, Repair};

use super::{Next, of_empty, of_problem, reclaimed};
use crate::calls::line;
use crate::question::results_tests::check_steps;
use crate::rows::tests::every_problem;

/// Returns the steps of `problem` of the records of `own`.
fn steps(problem: &Problem) -> Vec<Next> {
    let repair = Repair::MoveAside("/s/own`.json".into());
    of_problem("own", problem, Some(&repair))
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
    for problem in every_problem() {
        let steps = steps(&problem);
        assert!(!steps.is_empty(), "{problem:?}");
        check_steps(&steps);
    }
    check_steps(&[of_empty()]);
    check_steps(&[reclaimed("own", true)]);
    check_steps(&[reclaimed("own", false)]);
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
