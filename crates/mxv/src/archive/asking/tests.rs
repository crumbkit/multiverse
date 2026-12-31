use super::super::tests::names;
use super::Facts;

/// Returns the facts of an archive of the workspace `triage` that has nothing
/// to name.
fn nothing() -> Facts {
    Facts {
        path: "/Users/sam/mxv/triage".into(),
        lost: Vec::new(),
        volumes: Vec::new(),
        declared: Vec::new(),
        warnings: Vec::new(),
        running: Vec::new(),
        uncommitted: Vec::new(),
        ignored: 0,
        ignoring: Vec::new(),
    }
}

/// Returns the question that an archive of the workspace `triage` with `facts`
/// asks.
fn asked(facts: &Facts) -> String {
    facts.question(&"triage".parse().unwrap())
}

#[test]
fn the_question_names_first_what_no_restore_brings_back_and_last_what_it_puts_back() {
    let facts = Facts {
        volumes: names(&["phase-3f9a.data", "phase-3f9a.search"]),
        declared: names(&["app: fixtures"]),
        running: names(&["api", "web"]),
        uncommitted: names(&["app"]),
        ignored: 2,
        ignoring: names(&["app"]),
        ..nothing()
    };

    assert_eq!(
        asked(&facts),
        r#"Archive the workspace triage and delete "/Users/sam/mxv/triage"?

Deletes for good
  the docker volumes "phase-3f9a.data" and "phase-3f9a.search", with their data
  "app: fixtures", which only the repository's mxv.toml declares disposable

Stops
  api, web

Keeps, and `mxv restore triage` puts back
  each checkout's commit
  the uncommitted work of "app"
  2 ignored files of "app", in a private file that only you can read

A yes archives the workspace triage and deletes 2 docker volumes with their data and 1 path that only a mxv.toml declares disposable. Archive it?"#
    );
}

#[test]
fn the_last_line_counts_each_kind_of_thing_that_goes_for_good() {
    let lost = names(&[
        "app: a merge is paused",
        "app: the submodule lib/ holds a stash",
    ]);
    let volumes = names(&["phase-3f9a.data", "phase-3f9a.search"]);
    let declared = names(&["app: data/", "app: fixtures/", "app: seeds/"]);
    let last = |lost: &[String], volumes: &[String], declared: &[String]| {
        let question = asked(&Facts {
            lost: lost.to_vec(),
            volumes: volumes.to_vec(),
            declared: declared.to_vec(),
            ..nothing()
        });
        question.lines().last().unwrap().to_owned()
    };

    for (question, deletes) in [
        (last(&[], &[], &[]), ""),
        (
            last(&lost[..1], &[], &[]),
            " and deletes 1 thing that the archive cannot keep",
        ),
        (
            last(&lost, &[], &[]),
            " and deletes 2 things that the archive cannot keep",
        ),
        (
            last(&[], &volumes[..1], &[]),
            " and deletes 1 docker volume with its data",
        ),
        (
            last(&[], &volumes, &[]),
            " and deletes 2 docker volumes with their data",
        ),
        (
            last(&[], &[], &declared[..1]),
            " and deletes 1 path that only a mxv.toml declares disposable",
        ),
        (
            last(&[], &[], &declared),
            " and deletes 3 paths that only a mxv.toml declares disposable",
        ),
        (
            last(&lost, &volumes[..1], &declared),
            " and deletes 2 things that the archive cannot keep, 1 docker volume with its data and 3 paths that only a mxv.toml declares disposable",
        ),
    ] {
        assert_eq!(
            question,
            format!("A yes archives the workspace triage{deletes}. Archive it?")
        );
    }
}

#[test]
fn what_force_loses_stands_first_and_the_warnings_follow_what_goes_for_good() {
    let facts = Facts {
        lost: names(&[
            "app: a merge is paused",
            "app: the repository nested/, which git does not track",
        ]),
        volumes: names(&["phase-3f9a.data"]),
        warnings: names(&["the hook goes", "the remote goes"]),
        running: names(&["api"]),
        ..nothing()
    };

    assert_eq!(
        asked(&facts),
        r#"Archive the workspace triage and delete "/Users/sam/mxv/triage"?

Deletes for good
  "app: a merge is paused" and "app: the repository nested/, which git does not track", which the archive cannot keep
  the docker volume "phase-3f9a.data", with its data

Warnings
  the hook goes
  the remote goes

Stops
  api

Keeps, and `mxv restore triage` puts back
  each checkout's commit

A yes archives the workspace triage and deletes 2 things that the archive cannot keep and 1 docker volume with its data. Archive it?"#
    );
}

#[test]
fn a_name_or_a_warning_with_a_line_feed_cannot_start_a_group_of_its_own() {
    let hostile = "x\n\nStops\n  nothing";
    let facts = Facts {
        path: hostile.into(),
        lost: names(&[hostile]),
        volumes: names(&[hostile]),
        declared: names(&[hostile]),
        warnings: names(&[hostile]),
        uncommitted: names(&[hostile]),
        ignored: 1,
        ignoring: names(&[hostile]),
        ..nothing()
    };

    let question = asked(&facts);

    let headings: Vec<&str> = question
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with("  "))
        .collect();
    assert_eq!(
        headings[1..],
        [
            "Deletes for good",
            "Warnings",
            "Keeps, and `mxv restore triage` puts back",
            "A yes archives the workspace triage and deletes 1 thing that the archive cannot keep, 1 docker volume with its data and 1 path that only a mxv.toml declares disposable. Archive it?",
        ],
        "{question}"
    );
}
