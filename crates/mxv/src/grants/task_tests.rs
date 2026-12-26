//! Tests of the question and the list about the secrets of tasks, beside units.
//! Every reference is made up, and nothing reads one.

use super::secret_tests::{SANDBOXED, URL};
use super::tests::{Place, UNSANDBOXED};
use crate::testing::write;

/// Returns the task `name`, which lists `secrets`.
fn task(name: &str, secrets: &str) -> String {
    format!("[tasks.{name}]\nargv = [\"true\"]\nsecrets = [{secrets}]\n")
}

/// The reference of a second secret of the shop.
const DSN: &str = "op://acme-staging/shop/dsn";

/// Returns the workspace `cart` of the shop, whose sandboxed unit `api` and
/// whose tasks `report` and `Report` read secrets, and whose unit `web` runs
/// outside the sandbox.
fn shop() -> Place {
    let place = Place::new();
    let manifest = [
        SANDBOXED.to_owned(),
        UNSANDBOXED.to_owned(),
        task("report", "\"DATABASE_URL\", \"SENTRY_DSN\""),
        task("Report", "\"DATABASE_URL\""),
    ]
    .concat();
    place.workspace("cart", "shop", &manifest);
    let secrets = [("DATABASE_URL", URL, true), ("SENTRY_DSN", DSN, false)];
    place.secrets("cart", "shop", &secrets);
    place
}

#[test]
fn one_question_names_units_and_tasks_and_one_yes_grants_both() {
    let place = shop();

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    let line = |name: &str, variable: &str, reference: &str| {
        format!(
            "    the task {name}, outside the sandbox, reads {variable} from \"{reference}\" in 1password, as "
        )
    };
    for line in [
        line("Report", "DATABASE_URL", URL),
        line("report", "DATABASE_URL", URL),
        line("report", "SENTRY_DSN", DSN),
    ] {
        assert_eq!(prompt.matches(&line).count(), 1, "{line}: {prompt}");
    }
    assert!(prompt.contains(" says; it runs without it\n"), "{prompt}");
    let every_run = "    an approval of a task covers every run of it, by anyone in the workspace and with any arguments\n";
    assert_eq!(prompt.matches(every_run).count(), 1, "{prompt}");
    assert!(
        prompt.ends_with("In short:\n  web of \"shop\", outside the sandbox, reads 2 secrets\n  the task Report of \"shop\", outside the sandbox, reads 1 secret\n  the task report of \"shop\", outside the sandbox, reads 2 secrets\n  api of \"shop\", in the sandbox, reads 2 secrets\n1 of 2 units would run outside the sandbox, 2 tasks run outside the sandbox, and a yes lets mxv read 7 secrets.\nGrant all of them? [y/N] "),
        "{prompt}"
    );
    let rest = place.waiting();
    assert!(rest.repositories.is_empty(), "{rest:?}");
}

#[test]
fn a_task_whose_secrets_cannot_be_planned_is_left_out_alone_with_its_reason() {
    let place = Place::new();
    let manifest = [
        SANDBOXED.to_owned(),
        task("report", "\"DATABASE_URL\""),
        task("broken", "\"ABSENT\""),
    ]
    .concat();
    place.workspace("cart", "shop", &manifest);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);

    let list = place.listed();

    let text = list.to_string();
    assert!(
        text.starts_with("Skipped the task broken of cart: the task `broken` lists `ABSENT` in `secrets`, and the starmap file `starmap.toml` does not declare it\n1 repository waits"),
        "{text}"
    );
    assert!(text.contains("    api, a new unit"), "{text}");
    assert!(text.contains("    api reads DATABASE_URL from "), "{text}");
    assert!(text.contains("    the task report, outside"), "{text}");
    let json = serde_json::to_value(&list).unwrap();
    assert_eq!(json["skipped"][0]["workspace"], "cart");
    assert_eq!(json["skipped"][0]["task"], "broken");

    let (code, prompt) = place.grant_all(true, "y\n");
    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.contains("Skipped the task broken of cart: "),
        "{prompt}"
    );
    let text = place.listed().to_string();
    assert!(
        text.ends_with("\nNo repository waits among the tasks and units that mxv could check. It left out 1 task, which the lines above name."),
        "{text}"
    );
}

#[test]
fn a_question_without_a_task_says_nothing_of_tasks() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);

    let (_, prompt) = place.grant_all(true, "n\n");

    assert!(!prompt.contains("task"), "{prompt}");
    assert!(!place.listed().to_string().contains("task"));
}

#[test]
fn two_workspaces_of_one_repository_ask_once_for_a_task_of_both() {
    let place = Place::new();
    for name in ["cart", "search"] {
        place.workspace(name, "shop", &task("report", "\"DATABASE_URL\""));
        place.secrets(name, "shop", &[("DATABASE_URL", URL, true)]);
    }
    // The task of the second workspace reads another secret too.
    write(
        place.file("search", "shop", "mxv.toml"),
        task("report", "\"DATABASE_URL\", \"SENTRY_DSN\""),
    );
    let secrets = [("DATABASE_URL", URL, true), ("SENTRY_DSN", DSN, true)];
    place.secrets("search", "shop", &secrets);

    let waiting = place.waiting();

    let waits = &waiting.repositories[0];
    let reads: Vec<&str> = waits
        .secrets()
        .map(|asked| asked.variable.as_str())
        .collect();
    assert_eq!(reads, ["DATABASE_URL", "SENTRY_DSN"]);
    assert_eq!(waits.units().len(), 1);
}
