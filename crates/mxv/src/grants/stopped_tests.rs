//! Tests that stop a yes at each of its writes and compare what its failure
//! names with the grant files on disk. Every reference is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that the code under test writes"
)]

use std::fs;
use std::path::PathBuf;

use multiverse::phase::GrantPlace;
use multiverse::{AskedSecret, Error};

use super::agreement_tests::{JOB, JOBS, a_secret_in_two_asks, one_name_from_two_files_in};
use super::list::RoutineAs;
use super::secret_tests::{SANDBOXED, URL, spec};
use super::tests::{Place, UNSANDBOXED};
use super::waits::{Approval, Waits};
use super::{Selected, batch_question};
use crate::failures::MxvFailure;
use crate::question::ending::Screen;
use crate::run_failures::Unfinished;
use crate::testing::write;

/// Writes the approvals of `waits` until the write `stop`, which fails, and
/// returns the failure, or `None` when there are fewer writes.
pub(super) fn stopped(place: &Place, waits: &Waits, stop: usize) -> Option<Unfinished> {
    let (runs, mut writes) = (place.runs(), 0);
    let stopped = waits.grant_with(&mut |approval| {
        writes += 1;
        match approval {
            _ if writes == stop => Err(Error::GrantsBusy {
                path: PathBuf::from("/nowhere/lock"),
            }),
            Approval::Permissions(ask) => runs.grant(ask),
            Approval::Secrets(ask) => runs.grant_secrets(ask),
        }
    });
    let stopped = stopped.err()?;
    Some(Unfinished {
        error: MxvFailure::from(stopped.error),
        granted: Vec::new(),
        left: vec![waits.repository().to_owned()],
        first: *stopped.first,
    })
}

/// Reports whether the secret grant files on disk approve `asked` for the
/// repositories of `waits`, by the rule of the file: an entry that names a
/// place covers the unit of that place alone, and one that names none covers
/// each unit of its name.
fn approved(place: &Place, waits: &Waits, asked: &AskedSecret) -> bool {
    place.secret_files().into_iter().any(|file| {
        let text = fs::read_to_string(file).unwrap();
        let grant: serde_json::Value = serde_json::from_str(&text).unwrap();
        let paths: Vec<PathBuf> = serde_json::from_value(grant["paths"].clone()).unwrap();
        let entries = grant["apps"][asked.consumer.entry()].as_array();
        paths == waits.paths()
            && entries.into_iter().flatten().any(|entry| {
                let from: Option<GrantPlace> =
                    serde_json::from_value(entry["from"].clone()).unwrap();
                entry["variable"] == *asked.variable
                    && entry["reference"] == *asked.reference
                    && (from.is_none() || from == asked.from)
            })
    })
}

/// Stops the yes of `make`'s place at each write in turn, and checks that the
/// failure names under what was granted exactly the secrets that the files
/// approve, and that the next list holds exactly the others. Returns the
/// number of writes.
fn agrees_at_every_stop(make: &dyn Fn() -> Place) -> usize {
    for stop in 1..=9 {
        let place = make();
        let waiting = place.waiting();
        for waits in &waiting.repositories {
            let Some(failure) = stopped(&place, waits, stop) else {
                continue;
            };
            let message = failure.to_string();
            let (_, words) = message.split_once("; mxv granted ").unwrap();
            let (granted, left) = words.split_once(" and did not finish granting ").unwrap();
            for asked in waits.secrets() {
                let on_disk = approved(&place, waits, asked);
                // Until a secret is written, the words name them all as one.
                if waits.secrets().any(|asked| approved(&place, waits, asked)) {
                    let outside = waits.reads_outside(asked);
                    let mark = if outside {
                        ", outside the sandbox,"
                    } else {
                        ""
                    };
                    let name = format!("{}{mark} reads {}", asked.consumer, asked.variable);
                    let file = asked.file.display().to_string();
                    let in_words = |words: &str| {
                        let words = words.split(['(', ';', ')']).map(str::trim);
                        let mut named = words.filter(|words| words.starts_with(&name));
                        named.any(|words| words == name || words.contains(&file))
                    };
                    assert_eq!(in_words(granted), on_disk, "{stop} {name}: {message}");
                    assert_eq!(in_words(left), !on_disk, "{stop} {name}: {message}");
                } else {
                    assert!(!on_disk && !granted.contains(" reads "), "{message}");
                }
            }
        }
        let next = place.waiting();
        let again = |waits: &Waits| waits.secrets().count();
        let left: usize = next.repositories.iter().map(again).sum();
        let mut missing = 0;
        for waits in &waiting.repositories {
            let secrets = waits.secrets();
            missing += secrets
                .filter(|asked| !approved(&place, waits, asked))
                .count();
        }
        assert_eq!(left, missing, "{stop}: {next:?}");
        if missing == 0 {
            return stop;
        }
    }
    panic!("a yes has fewer writes")
}

/// Returns two workspaces of the one repository `shop`. In `checkout` its own
/// mxv.toml declares the unit `api` as `declared`, and in `own` the
/// workspace's manifest declares `api` outside the sandbox. Each reads API_KEY
/// from the reference beside its name.
fn one_checkout(checkout: (&str, &str), own: (&str, &str), declared: &str) -> Place {
    let place = Place::new();
    for (name, reference) in [checkout, own] {
        place.workspace(name, "shop", declared);
        place.secrets(name, "shop", &[("API_KEY", reference, name == own.0)]);
    }
    write(
        place.dir.path().join(format!("mxv/{}/mxv.toml", own.0)),
        "[processes.api]\nargv = [\"true\"]\n",
    );
    place
}

/// The reference that the units of both workspaces read, and another one.
const ONE: &str = "op://acme-staging/shop/one";
const TWO: &str = "op://acme-staging/shop/two";

#[test]
fn one_approval_of_a_set_with_one_checkout_is_printed_and_written_once_and_keeps_the_mark() {
    for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
        let place = one_checkout((checkout, ONE), (own, ONE), SANDBOXED);
        // A person let the unit of the workspace's manifest run outside the
        // sandbox before.
        let named = Selected::Named(vec![own.parse().unwrap()]);
        let runs = place.runs();
        let earlier = super::waiting(&runs, &place.store(), &named, true).unwrap();
        let earlier = earlier.repositories[0].permissions().unwrap();
        runs.grant(earlier).unwrap();

        let waiting = place.waiting();
        let prompt = batch_question(Screen::TESTED, &waiting).text;
        let list = place.listed();

        for text in [&prompt, &list.to_string()] {
            assert_eq!(text.matches(ONE).count(), 1, "{text}");
            assert!(
                text.contains("  api, outside the sandbox, reads API_KEY from "),
                "{text}"
            );
        }
        // The yes does not let the unit out, because an earlier one did.
        assert!(!prompt.contains("would run"), "{prompt}");
        let row = &serde_json::to_value(&list).unwrap()["repositories"][0]["secrets"];
        assert_eq!(row.as_array().unwrap().len(), 1, "{row}");
        assert_eq!(row[0]["outside_sandbox"], true);
        assert_eq!(row[0]["required"], true);
        // One of the two units needs the secret, so the details do not say that
        // it starts without it.
        let details = list.showing(RoutineAs::Details).to_string();
        assert_eq!(
            details.matches("    read API_KEY from ").count(),
            1,
            "{details}"
        );
        assert!(!details.contains("starts without it"), "{details}");
        // One write holds it, so no second one can fail.
        assert!(stopped(&place, &waiting.repositories[0], 2).is_none());
        assert!(place.waiting().repositories.is_empty());
    }
}

#[test]
fn two_sandboxed_units_of_one_name_in_a_set_with_one_checkout_have_one_approval() {
    let place = one_checkout(("cart", ONE), ("cart2", ONE), SANDBOXED);
    let own = place.dir.path().join("mxv/cart2/mxv.toml");
    write(own, SANDBOXED);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert_eq!(prompt.matches(ONE).count(), 1, "{prompt}");
    assert!(!prompt.contains("outside the sandbox"), "{prompt}");
    let rest = place.waiting();
    assert!(
        rest.repositories
            .iter()
            .all(|waits| waits.secrets().next().is_none())
    );
}

#[test]
fn with_several_checkouts_the_two_units_keep_an_approval_each() {
    for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
        let place = one_name_from_two_files_in(checkout, own);
        for name in [checkout, own] {
            place.secrets(name, "shop", &[("API_KEY", ONE, true)]);
        }

        let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

        assert_eq!(prompt.matches(ONE).count(), 2, "{prompt}");
    }
}

#[test]
fn a_stopped_yes_names_what_the_files_hold_with_one_checkout() {
    for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
        for second in [ONE, TWO] {
            for declared in [SANDBOXED, UNSANDBOXED] {
                let declared = declared.replace(".web]", ".api]");
                let make = || one_checkout((checkout, ONE), (own, second), &declared);
                assert_eq!(agrees_at_every_stop(&make), 3, "{checkout} {second}");
            }
        }
    }
}

#[test]
fn a_stopped_yes_names_what_the_files_hold_with_several_checkouts() {
    for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
        for second in [ONE, TWO] {
            let make = || {
                let place = one_name_from_two_files_in(checkout, own);
                for (name, reference) in [(checkout, ONE), (own, second)] {
                    place.secrets(name, "shop", &[("API_KEY", reference, true)]);
                    write(
                        place.file(name, "billing", "jobs.toml"),
                        spec(&[("JOB_KEY", JOB, true)]),
                    );
                }
                place
            };
            assert_eq!(agrees_at_every_stop(&make), 4, "{checkout} {second}");
        }
    }
}

#[test]
fn a_stopped_yes_names_what_the_files_hold_with_three_secret_grants_in_one_set() {
    let make = || {
        let place = one_name_from_two_files_in("a", "b");
        // The unit billing-jobs of c comes from the workspace's own manifest,
        // and its shop-api from the checkout.
        place.workspace_of(
            "c",
            &[("billing", "billing", ""), ("shop", "shop", SANDBOXED)],
        );
        write(
            place.dir.path().join("mxv/c/mxv.toml"),
            "[processes.billing-jobs]\nargv = [\"true\"]\nstarmap = \"billing/jobs.toml\"\n",
        );
        for (name, key, job) in [("a", ONE, ONE), ("b", ONE, TWO), ("c", TWO, TWO)] {
            place.secrets(name, "shop", &[("API_KEY", key, true)]);
            write(
                place.file(name, "billing", "jobs.toml"),
                spec(&[("JOB_KEY", job, true)]),
            );
        }
        place
    };
    assert_eq!(agrees_at_every_stop(&make), 5);
}

#[test]
fn a_stopped_yes_names_what_the_files_hold_with_two_sets_that_share_secrets() {
    let make = || {
        let place = a_secret_in_two_asks();
        place.workspace_of(
            "check",
            &[
                ("audit", "audit", ""),
                ("billing", "billing", JOBS),
                ("shop", "shop", SANDBOXED),
            ],
        );
        write(
            place.file("check", "billing", "jobs.toml"),
            spec(&[("JOB_KEY", JOB, true)]),
        );
        place.secrets("check", "shop", &[("API_KEY", ONE, true)]);
        place.workspace("mail", "mail", SANDBOXED);
        place.secrets("mail", "mail", &[("API_KEY", ONE, false)]);
        place
    };
    assert_eq!(agrees_at_every_stop(&make), 4);
}

#[test]
fn a_cut_list_names_the_units_outside_the_sandbox_first_and_counts_the_others() {
    let place = one_name_from_two_files_in("cart", "cart2");
    write(
        place.file("cart", "shop", "mxv.toml"),
        "[processes.api]\nargv = [\"true\"]\n",
    );
    let many: Vec<String> = (0..12).map(|index| format!("JOB_{index}")).collect();
    let jobs: Vec<(&str, &str, bool)> = many.iter().map(|name| (&**name, JOB, true)).collect();
    write(place.file("cart", "billing", "jobs.toml"), spec(&jobs));
    for (name, count) in [("cart", 6), ("cart2", 1)] {
        let keys: Vec<String> = (0..count).map(|index| format!("KEY_{index}")).collect();
        let keys: Vec<(&str, &str, bool)> = keys.iter().map(|key| (&**key, URL, true)).collect();
        place.secrets(name, "shop", &keys);
    }
    let waiting = place.waiting();

    let failure = stopped(&place, &waiting.repositories[0], 3).unwrap();

    let message = failure.to_string();
    let (_, words) = message
        .split_once("18 secrets of \"billing+shop\" (")
        .unwrap();
    let (words, _) = words.split_once(')').unwrap();
    let words: Vec<&str> = words.split("; ").collect();
    assert_eq!(words.len(), 6, "{message}");
    for named in &words[..5] {
        assert!(
            named.starts_with("shop-api, outside the sandbox, reads KEY_"),
            "{message}"
        );
    }
    assert_eq!(
        words[5], "and 13 more, 1 of them outside the sandbox",
        "{message}"
    );
}
