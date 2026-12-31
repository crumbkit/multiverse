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

A yes archives the workspace triage and deletes 1 path that only a mxv.toml declares disposable. Archive it?"#
    );
}

#[test]
fn what_force_loses_stands_first_and_the_warnings_follow_what_goes_for_good() {
    let facts = Facts {
        lost: names(&["app: big.bin", "app: a paused merge"]),
        volumes: names(&["phase-3f9a.data"]),
        warnings: names(&["the hook goes", "the remote goes"]),
        running: names(&["api"]),
        ..nothing()
    };

    assert_eq!(
        asked(&facts),
        r#"Archive the workspace triage and delete "/Users/sam/mxv/triage"?

Deletes for good
  "app: big.bin" and "app: a paused merge", which the archive cannot keep
  the docker volume "phase-3f9a.data", with its data

Warnings
  the hook goes
  the remote goes

Stops
  api

Keeps, and `mxv restore triage` puts back
  each checkout's commit

A yes archives the workspace triage. Archive it?"#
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
            "A yes archives the workspace triage and deletes 1 path that only a mxv.toml declares disposable. Archive it?",
        ],
        "{question}"
    );
}
