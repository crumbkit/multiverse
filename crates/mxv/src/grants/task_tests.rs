//! Tests of the question and the list about the secrets of tasks, beside units.
//! Every reference is made up, and nothing reads one.

use super::list::RoutineAs;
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
    let details = place.listed().showing(RoutineAs::Details).to_string();

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    let line = |name: &str, variable: &str, reference: &str| {
        format!(
            "\n  the task {name}, outside the sandbox, reads {variable} from \"{reference}\" in 1password\n"
        )
    };
    for line in [
        line("Report", "DATABASE_URL", URL),
        line("report", "DATABASE_URL", URL),
        line("report", "SENTRY_DSN", DSN),
    ] {
        assert_eq!(prompt.matches(&line).count(), 1, "{line}: {prompt}");
    }
    let every_run = "\n  an approval of a task covers every run of it, by anyone in the workspace and with any arguments\n";
    assert_eq!(prompt.matches(every_run).count(), 1, "{prompt}");
    assert!(
        prompt.contains("\n  web would run outside the sandbox, "),
        "{prompt}"
    );
    let file = place.file("cart", "shop", "starmap.toml");
    assert!(
        details.contains(&format!(
            "\n  the task report, outside the sandbox:\n    read DATABASE_URL from \"{URL}\" in 1password, as\n      \"{file}\" says\n    read SENTRY_DSN from \"{DSN}\" in 1password, as\n      \"{file}\" says; it runs without it\n    an approval of a task covers every run of it, ",
            file = file.display()
        )),
        "{details}"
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
    assert!(text.contains("    api writes \"target\", "), "{text}");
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
