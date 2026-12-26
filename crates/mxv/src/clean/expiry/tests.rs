use std::time::{Duration, UNIX_EPOCH};

use multiverse::{Archive, Held, Unexpired};

use super::{Due, age, expired_age, retain, words};
use crate::config::Retain;
use crate::question::results_tests::check_text;
use crate::rows::Expires;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Returns an archive of the workspace `name` made at `time`, which keeps
/// `ignored` files.
fn archive(name: &str, time: u64, ignored: usize) -> Archive {
    let entries: Vec<serde_json::Value> = (0..ignored)
        .map(|index| {
            serde_json::json!({
                "path": format!("app/.env.{index}"),
                "kind": "file",
                "size": 1,
                "mode": 0o600,
                "digest": "0",
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "version": 3,
        "id": "0123456789abcdef0123456789abcdef",
        "state": "archived",
        "time": time,
        "name": name,
        "kind": "clone",
        "path": format!("/mxv/{name}"),
        "checkouts": [],
        "ignored": entries,
    }))
    .unwrap()
}

fn due(name: &str, days: u32, ignored: usize, volumes: &[&str]) -> Due {
    Due {
        archive: archive(name, 0, ignored),
        age: DAY * days,
        services: None,
        volumes: volumes.iter().map(|name| (*name).to_owned()).collect(),
        bytes: 0,
    }
}

#[test]
fn retain_defaults_to_thirty_days_and_zero_turns_expiry_off() {
    assert_eq!(retain(None), Some(DAY * 30));
    assert_eq!(retain(Some(Retain::After(DAY * 10))), Some(DAY * 10));
    assert_eq!(retain(Some(Retain::Off)), None);
}

#[test]
fn an_archive_from_the_future_and_one_exactly_retain_old_are_kept() {
    let made = archive("triage", 1_000, 0);
    let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    let retain = Duration::from_secs(50);
    assert_eq!(age(&made, at(999)), None);
    assert_eq!(expired_age(&made, retain, at(999)), None);
    assert_eq!(expired_age(&made, retain, at(1_050)), None);
    assert_eq!(
        expired_age(&made, retain, at(1_051)),
        Some(Duration::from_secs(51))
    );
}

#[test]
fn the_reasons_give_ages_in_days_so_the_age_and_retain_differ() {
    assert_eq!(
        words::expired(DAY * 34, DAY * 30),
        "archived 34d ago, longer than retain (30d)"
    );
    assert_eq!(words::length(DAY * 7), "7d");
    assert_eq!(words::length(DAY + DAY / 2), "36h");
    assert_eq!(words::length(Duration::from_secs(90)), "90s");
    assert_eq!(words::length(Duration::ZERO), "0s");
}

#[test]
fn the_question_is_the_approved_line_under_what_goes_with_each_archive() {
    let (spike, billing) = (due("spike", 34, 0, &[]), due("billing", 41, 0, &[]));
    assert_eq!(
        words::question(&[&spike, &billing], DAY * 30),
        "spike: archived 34d ago, longer than retain (30d)\nbilling: archived 41d ago, longer than retain (30d)\nDelete the archives spike (archived 34d ago) and billing (archived 41d ago), older than retain (30d), with their pins, docker volumes and service data, and the secrets saved for their workspaces in the login Keychain? `mxv restore` cannot bring them back afterwards."
    );
    let mut spike = due("spike", 34, 2, &["mxv-2b91-db", "mxv-2b91-redis"]);
    spike.services = Some("/data/mxv/services/0123".into());
    assert_eq!(
        words::question(&[&spike], DAY * 30),
        "spike: archived 34d ago, longer than retain (30d)\n  docker volume \"mxv-2b91-db\"\n  docker volume \"mxv-2b91-redis\"\n  service data, such as its local databases\n  ignored file \"app/.env.0\"\n  ignored file \"app/.env.1\"\nDelete the archive spike (archived 34d ago), older than retain (30d), with its pins, docker volumes and service data, and the secrets saved for its workspace in the login Keychain? `mxv restore` cannot bring it back afterwards."
    );
}

#[test]
fn of_many_ignored_files_the_question_names_the_first_few_and_counts_the_others() {
    let spike = due("spike", 34, 66, &[]);
    let lines = words::details(&[&spike], DAY * 30);
    assert_eq!(lines.len(), 7, "{lines:?}");
    assert_eq!(lines[5], "  ignored file \"app/.env.4\"");
    assert_eq!(lines[6], "  and 61 more ignored files");
}

/// Returns one value of each [`Held`]. The `match` fails to compile when one
/// is added, until this list holds it.
fn every_held(count: usize) -> Vec<Held> {
    let _ = |held: Held| match held {
        Held::StoppedRestore
        | Held::Commits(_)
        | Held::UncommittedWork
        | Held::Stashes(_)
        | Held::Branches(_)
        | Held::Tags(_)
        | Held::WorktreeReferences(_)
        | Held::LooseFiles
        | Held::WorkspaceManifest
        | Held::HostFiles(_) => (),
    };
    vec![
        Held::StoppedRestore,
        Held::Commits(count),
        Held::UncommittedWork,
        Held::Stashes(count),
        Held::Branches(count),
        Held::Tags(count),
        Held::WorktreeReferences(count),
        Held::LooseFiles,
        Held::WorkspaceManifest,
        Held::HostFiles(count),
    ]
}

/// Returns one value of each reason that keeps an archive.
fn every_reason() -> Vec<Unexpired> {
    let _ = |why: &Unexpired| match why {
        Unexpired::Holds(_)
        | Unexpired::HalfMoved(_)
        | Unexpired::UsedByWorkspace(_)
        | Unexpired::UsedByArchive(_)
        | Unexpired::Unreadable { .. } => (),
    };
    let other = || "other".parse().unwrap();
    let mut all: Vec<Unexpired> = [1, 3]
        .into_iter()
        .flat_map(every_held)
        .map(|held| Unexpired::Holds(vec![held]))
        .collect();
    all.extend([
        Unexpired::Holds(every_held(2).split_off(1)),
        Unexpired::HalfMoved(other()),
        Unexpired::UsedByWorkspace(other()),
        Unexpired::UsedByArchive(other()),
        Unexpired::Unreadable {
            reason: "the record \"/s/a.json\" is damaged".to_owned(),
        },
    ]);
    all
}

#[test]
fn a_kept_archive_says_what_it_holds_in_the_approved_words() {
    let kept = |held| {
        let why = Unexpired::Holds(held);
        words::kept(DAY * 52, &words::unexpired("reports", &why))
    };
    assert_eq!(
        kept(vec![Held::Commits(3)]),
        "archived 52d ago, but it holds 3 commits that exist only on this machine; do not delete it unless you no longer need those commits"
    );
    assert_eq!(
        kept(vec![Held::UncommittedWork]),
        "archived 52d ago, but it holds uncommitted work that exists only on this machine; do not delete it unless you no longer need that work"
    );
    assert_eq!(
        kept(vec![Held::Commits(1), Held::Stashes(2), Held::LooseFiles]),
        "archived 52d ago, but it holds 1 commit, 2 stashes and loose files from the workspace's folder that exist only on this machine; do not delete it unless you no longer need any of them"
    );
    let never = |held| Expires::never(words::never(&Unexpired::Holds(held))).to_string();
    assert_eq!(
        never(vec![Held::Commits(3)]),
        "never: it holds local commits"
    );
    assert_eq!(Expires::at(1_800_000_000).to_string(), "2027-01-15");
}

#[test]
fn every_text_of_the_expiry_names_no_command_that_can_lose_work() {
    for why in every_reason() {
        check_text(&words::kept(DAY * 52, &words::unexpired("own", &why)));
        check_text(&words::never(&why));
    }
    for text in [
        words::unchecked("git failed"),
        words::broken("the archive stopped before it finished"),
        words::nothing(DAY * 30),
        words::OFF.to_owned(),
        words::with_each(),
        words::secrets(2),
        words::unknown("the config file is invalid"),
        words::kept(DAY * 52, words::GONE),
        words::due(1, DAY * 30),
        words::due(2, DAY * 30),
        words::NEVER_OFF.to_owned(),
        words::NEVER_UNCHECKED.to_owned(),
    ] {
        check_text(&text);
    }
    assert_eq!(
        words::due(2, DAY * 30),
        "2 archives are older than retain (30d); mxv clean --expire --dry-run lists them"
    );
}
