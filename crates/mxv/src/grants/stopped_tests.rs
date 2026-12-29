//! Tests that stop a yes at each of its writes and compare what its failure
//! names with the grant files on disk. Every reference is made up.

use std::path::PathBuf;

use multiverse::Error;

use super::list::RoutineAs;
use super::secret_tests::{SANDBOXED, two_combinations};
use super::tests::{Place, UNSANDBOXED};
use super::waits::{Approval, Waits, grant_with};
use super::{Selected, batch_question};
use crate::question::ending::Screen;
use crate::run_failures::Unfinished;
use crate::testing::write;

/// Writes the approvals of `repositories` until the write `stop`, which fails,
/// and returns the failure, or `None` when there are fewer writes.
fn stopped(place: &Place, repositories: &[Waits], stop: usize) -> Option<Unfinished> {
    let (runs, mut writes) = (place.runs(), 0);
    let stopped = grant_with(repositories, &mut |approval| {
        writes += 1;
        match approval {
            _ if writes == stop => Err(Error::GrantsBusy {
                path: PathBuf::from("/nowhere/lock"),
            }),
            Approval::Permissions(ask) => runs.grant(ask),
            Approval::Secrets(ask) => runs.grant_secrets(ask),
        }
    });
    stopped.err().map(Unfinished::from)
}

/// The reference that the units of both workspaces read, and another one.
const ONE: &str = "op://acme-staging/shop/one";
const TWO: &str = "op://acme-staging/shop/two";

/// Returns two workspaces of the repository `shop`, beside `billing` when
/// `several`. In `checkout` its own mxv.toml declares the unit `api` inside the
/// sandbox, and in `own` the workspace's manifest declares `api` outside it. Each
/// reads API_KEY from the reference beside its name.
fn one_name_from_two_files(checkout: (&str, &str), own: (&str, &str), several: bool) -> Place {
    let place = Place::new();
    for (name, reference) in [checkout, own] {
        let shop = if name == own.0 { "" } else { SANDBOXED };
        let mut checkouts = vec![("shop", "shop", shop)];
        checkouts.extend(several.then_some(("billing", "billing", "")));
        place.workspace_of(name, &checkouts);
        place.secrets(name, "shop", &[("API_KEY", reference, name == own.0)]);
    }
    let cwd = if several { "cwd = \"shop\"\n" } else { "" };
    write(
        place.dir.path().join(format!("mxv/{}/mxv.toml", own.0)),
        format!("[processes.api]\nargv = [\"true\"]\n{cwd}"),
    );
    place
}

#[test]
fn two_units_that_share_one_approval_are_printed_and_written_once_and_keep_the_mark() {
    for several in [false, true] {
        for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
            let place = one_name_from_two_files((checkout, ONE), (own, ONE), several);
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
            // One of the two units needs the secret, so the details do not say
            // that it starts without it.
            let details = list.showing(RoutineAs::Details).to_string();
            assert_eq!(
                details.matches("    read API_KEY from ").count(),
                1,
                "{details}"
            );
            assert!(!details.contains("starts without it"), "{details}");
            // One write holds it, so no second one can fail.
            assert!(stopped(&place, &waiting.repositories, 2).is_none());
            assert!(place.waiting().repositories.is_empty());
        }
    }
}

#[test]
fn two_units_that_share_one_approval_ask_for_the_references_of_both() {
    for several in [false, true] {
        for (checkout, own) in [("cart", "cart2"), ("cart2", "cart")] {
            let place = one_name_from_two_files((checkout, ONE), (own, TWO), several);

            let (code, prompt) = place.grant_all(true, "y\n");

            assert_eq!(code, None, "{prompt}");
            for text in [ONE, TWO, "api would run outside the sandbox"] {
                assert_eq!(prompt.matches(text).count(), 1, "{text}: {prompt}");
            }
            assert!(place.waiting().repositories.is_empty());
        }
    }
}

#[test]
fn a_stopped_yes_names_what_the_files_hold_and_the_next_question_asks_for_the_rest() {
    let make = || {
        let place = two_combinations(&[("KEY", ONE, true)], &[("KEY", TWO, true)]);
        place.workspace("zoo", "zoo", UNSANDBOXED);
        place
    };
    // The writes are the permissions of billing and search, those of shop, its
    // secrets, and the permissions of zoo.
    for (stop, granted, left) in [
        (1, "none", "\"billing\", \"search\", \"shop\", \"zoo\""),
        (2, "\"billing\"", "\"search\", \"shop\", \"zoo\""),
        (3, "\"billing\", \"search\"", "\"shop\", \"zoo\""),
        (
            4,
            "\"billing\", \"search\", the permissions of \"shop\"",
            "the secrets of \"shop\", \"zoo\"",
        ),
        (5, "\"billing\", \"search\", \"shop\"", "\"zoo\""),
    ] {
        let place = make();

        let failure = stopped(&place, &place.waiting().repositories, stop).unwrap();

        let message = failure.to_string();
        let words = format!("; mxv granted {granted} and did not finish granting {left}");
        assert!(message.ends_with(&words), "{stop}: {message}");
        assert!(!message.contains("op://"), "{message}");
        let next = place.waiting();
        let names: Vec<String> = next.repositories.iter().map(asks).collect();
        let shop = if stop < 4 {
            "shop both"
        } else {
            "shop secrets"
        };
        let rest = [
            "billing permissions",
            "search permissions",
            shop,
            "zoo permissions",
        ];
        let done = if stop > 3 { stop - 2 } else { stop - 1 };
        let done = if stop == 5 { 3 } else { done };
        assert_eq!(names, rest[done..], "{stop}");
    }
    let place = make();
    assert!(stopped(&place, &place.waiting().repositories, 6).is_none());
    assert!(place.waiting().repositories.is_empty());
}

/// Returns the name of the repository of `waits` and what it asks for.
fn asks(waits: &Waits) -> String {
    let what = match (waits.permissions(), waits.secrets().next()) {
        (Some(_), Some(_)) => "both",
        (Some(_), None) => "permissions",
        (None, _) => "secrets",
    };
    format!("{} {what}", waits.repository())
}
