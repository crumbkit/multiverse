//! Tests of the steps and fields of a task that did not run for want of a
//! secret, and the cases that every check of mxv's steps reads.

use std::path::PathBuf;

use crumbkit::{Call, Failure, Recovery, Then};
use multiverse::{Consumer, SecretFailure, SecretProblem, SecretSource, TaskConsumer};

use super::owned;
use crate::run_failures::secrets::Withheld;
use crate::run_failures::{RunFailure, TaskCall};

/// Returns the failure `problem` of a secret of the task `report`, which the
/// caller ran with the words `words` after its name, and with `--no-services`
/// and `--now` when `no_services` is set.
fn of_task(
    text: &str,
    problem: SecretProblem,
    sign_in: Option<&str>,
    no_services: bool,
    words: &[&str],
) -> RunFailure {
    let source = SecretSource::Reference {
        store: owned("1password"),
        reference: owned(text),
    };
    let task = TaskConsumer::named("report", None).unwrap();
    let consumer = Consumer::Task(Box::new(task));
    let mut failure = SecretFailure::new(consumer, owned("API_TOKEN"), source, problem);
    failure.file = PathBuf::from(text);
    failure.sign_in_table = sign_in.map(|_| owned("api_token"));
    let words = ["report"].iter().chain(words).map(|word| owned(word));
    RunFailure::Secret {
        workspace: owned("triage"),
        failure: Box::new(Withheld {
            failure,
            sign_in: sign_in.map(owned),
            still_runs: false,
            restart: false,
            now: false,
            task: Some(TaskCall {
                repo: Some(owned("api")),
                no_services,
                now: no_services,
                words: words.collect(),
            }),
        }),
    }
}

/// Returns the reason of a store that is locked.
fn locked() -> SecretProblem {
    SecretProblem::Unavailable {
        reason: owned("the secret store is locked"),
    }
}

/// Returns a task that did not run for each reason that a secret has no value,
/// with `text` in each value that a repository or the caller gives.
pub(super) fn cases(text: &str) -> Vec<RunFailure> {
    let words = ["--since", "a week"];
    vec![
        of_task(text, SecretProblem::NotGranted, None, false, &[text]),
        of_task(text, locked(), None, false, &[text]),
        of_task(text, locked(), Some("op signin"), true, &words),
    ]
}

/// Returns the words and the step of the recovery of `failure`.
fn step(failure: &RunFailure) -> (String, Then) {
    let Recovery::After { repair, then } = failure.recovery() else {
        panic!("no repair before the step: {failure:?}");
    };
    (repair, then)
}

#[test]
fn a_task_whose_secret_cannot_be_read_repeats_the_callers_run_and_no_other_one() {
    let words = ["--since", "a week"];
    let (repair, then) = step(&of_task("x", locked(), None, true, &words));

    let run = Call::new(&["run"])
        .value("workspace", "triage")
        .value("repo", "api")
        .flag("no_services")
        .flag("now")
        .value("words", "report")
        .value("words", "--since")
        .value("words", "a week");
    assert_eq!(then, Then::Terminal(run));
    assert!(repair.starts_with("let a person do this: "), "{repair}");
    assert!(!repair.contains("container"), "{repair}");

    // No command line prints this word, so the caller repeats its request.
    let (_, then) = step(&of_task("x", locked(), None, false, &["\u{1b}[2J"]));
    assert_eq!(then, Then::Retry);
}

#[test]
fn a_task_without_an_approval_leaves_mxv_grant_to_a_person_and_the_list_to_anyone() {
    let failure = of_task("x", SecretProblem::NotGranted, None, false, &[]);

    let (repair, then) = step(&failure);

    let grant = Call::new(&["grant"]).value("workspaces", "triage");
    assert_eq!(then, Then::Terminal(grant));
    assert!(
        repair.ends_with("because the command asks that person to let mxv read API_TOKEN from 1password for the task report, and to grant all else that the workspace triage waits for, and each grant covers every workspace that contains its repository, later ones included, except that the grant of a workspace's own units and tasks covers that workspace only"),
        "{repair}"
    );
    let list = Call::new(&["grant"]).flag("list");
    assert_eq!(failure.alternatives(), [Recovery::Run(list)]);
    let fields = format!("{:?}", failure.fields());
    assert!(fields.contains("\"task\""), "{fields}");
    assert!(!fields.contains("\"unit\""), "{fields}");
}
