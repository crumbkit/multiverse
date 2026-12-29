//! Tests of the question and the list of `mxv grant` about secrets, alone and
//! beside permissions. Every reference is made up, and nothing reads one.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that the code under test writes"
)]

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use super::list::RoutineAs;
use super::tests::{Place, UNSANDBOXED};
use super::waiting::Waiting;
use super::{GrantList, Selected, batch_question, question, waiting};
use crate::question::ending::Screen;
use crate::testing::write;

/// The unit `api`, which writes `target` inside the sandbox and reads the
/// secrets of `starmap.toml`.
pub(super) const SANDBOXED: &str =
    "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n";

/// The reference of a secret of the shop.
pub(super) const URL: &str = "op://acme-staging/shop/url";

/// Returns a starmap file with a secret for each of `secrets`: a variable, its
/// reference, and whether the unit needs it.
pub(super) fn spec(secrets: &[(&str, &str, bool)]) -> String {
    let secret = |(variable, reference, required): &(&str, &str, bool)| {
        let unset = if *required { "required" } else { "optional" };
        format!(
            "[variables.{variable}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"{reference}\" }}\n\n"
        )
    };
    secrets.iter().map(secret).collect()
}

impl Place {
    /// Returns the path of the file `file` in the checkout `repository` of the
    /// workspace `name`.
    pub(super) fn file(&self, name: &str, repository: &str, file: &str) -> PathBuf {
        let workspace = self.dir.path().join("mxv").join(name);
        workspace.join(repository).join(file)
    }

    /// Writes the starmap file of the checkout `repository` of the workspace
    /// `name`, with `secrets` as [`spec`] writes them.
    pub(super) fn secrets(&self, name: &str, repository: &str, secrets: &[(&str, &str, bool)]) {
        write(self.file(name, repository, "starmap.toml"), spec(secrets));
    }

    /// Returns what every live workspace waits for.
    pub(super) fn waiting(&self) -> Waiting {
        waiting(&self.runs(), &self.store(), &Selected::All, true).unwrap()
    }

    /// Returns the list of what every live workspace waits for.
    pub(super) fn listed(&self) -> GrantList {
        GrantList::new(self.waiting(), false, &Selected::All)
    }

    /// Grants the permissions of every live workspace and no secret.
    pub(super) fn grant_permissions(&self) {
        for waits in &self.waiting().repositories {
            self.runs().grant(waits.permissions().unwrap()).unwrap();
        }
    }

    /// Returns the secret grant files among [`Place::grant_files`].
    pub(super) fn secret_files(&self) -> Vec<PathBuf> {
        let mut files = self.grant_files();
        files.retain(|path| path.to_string_lossy().ends_with(".secrets.json"));
        files
    }
}

#[test]
fn the_list_names_each_missing_secret_when_every_permission_is_granted() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.grant_permissions();

    let list = place.listed();

    let file = place.file("cart", "shop", "starmap.toml");
    let file = file.display();
    assert_eq!(
        list.to_string(),
        format!(
            "1 repository waits for a person's grant (1 workspace):\n\n  \"shop\", workspace cart\n    api reads DATABASE_URL from \"{URL}\" in 1password\n\nA person grants these at a terminal with: mxv grant --all"
        )
    );
    let row = &serde_json::to_value(&list).unwrap()["repositories"][0];
    assert_eq!(row["asks"], serde_json::json!([]));
    assert_eq!(
        row["secrets"],
        serde_json::json!([{
            "unit": "api",
            "variable": "DATABASE_URL",
            "store": "1password",
            "reference": URL,
            "file": file.to_string(),
            "required": true,
            "outside_sandbox": false,
        }])
    );
}

#[test]
fn the_details_mark_a_secret_that_its_unit_starts_without() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    let dsn = "op://acme-staging/shop/dsn";
    place.secrets(
        "cart",
        "shop",
        &[("DATABASE_URL", URL, true), ("SENTRY_DSN", dsn, false)],
    );

    let list = place.listed().showing(RoutineAs::Details);

    let text = list.to_string();
    let file = place.file("cart", "shop", "starmap.toml");
    let file = file.display();
    for lines in [
        format!("\n    read DATABASE_URL from \"{URL}\" in 1password, as\n      \"{file}\" says\n"),
        format!(
            "\n    read SENTRY_DSN from \"{dsn}\" in 1password, as\n      \"{file}\" says; it starts without it\n"
        ),
    ] {
        assert!(text.contains(&lines), "{lines}: {text}");
    }
    let secrets = &serde_json::to_value(&list).unwrap()["repositories"][0]["secrets"];
    assert_eq!(secrets[0]["required"], true);
    assert_eq!(secrets[1]["required"], false);
}

#[test]
fn one_yes_grants_the_permissions_and_the_secrets_of_every_listed_repository() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.workspace("mail", "mail", UNSANDBOXED);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.starts_with(&format!("2 repositories ask for access that leaves their workspaces:\n\n  \"mail\", for mail\n    web would run outside the sandbox, with everything your account can reach\n  \"shop\", for cart\n    api reads DATABASE_URL from \"{URL}\" in 1password\n    api writes \"target\", which git could not check\n\nA yes covers ")),
        "{prompt}"
    );
    assert!(prompt.ends_with("\nGrant all of this? [y/N] "), "{prompt}");
    assert_eq!(place.grant_files().len(), 3);
    let rest = place.waiting();
    assert!(rest.repositories.is_empty(), "{rest:?}");
}

#[test]
fn a_no_writes_neither_file() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);

    let (code, prompt) = place.grant_all(true, "n\n");

    assert_eq!(code.as_deref(), Some("mxv::permissions::not_granted"));
    assert!(prompt.ends_with("Granted nothing.\n"), "{prompt}");
    assert!(place.grant_files().is_empty());
}

#[test]
fn a_no_to_secrets_alone_writes_nothing_and_is_secret_not_granted() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.grant_permissions();

    let (code, prompt) = place.grant_all(true, "n\n");

    assert_eq!(code.as_deref(), Some("mxv::secret::not_granted"));
    assert!(
        prompt.starts_with(&format!("\"shop\" asks for access that leaves its workspace:\n\n  api reads DATABASE_URL from \"{URL}\" in 1password\n\nA yes covers every workspace that contains \"shop\", later ones too.\nType d for details.\nGrant this? [y/N] ")),
        "{prompt}"
    );
    assert!(place.secret_files().is_empty());
}

#[test]
fn two_workspaces_of_one_repository_with_different_references_list_both() {
    let place = Place::new();
    let other = "op://acme-staging/shop/other-url";
    for (name, reference) in [("cart", URL), ("search", other)] {
        place.workspace(name, "shop", SANDBOXED);
        place.secrets(name, "shop", &[("DATABASE_URL", reference, true)]);
    }

    let text = place.listed().to_string();
    let (code, prompt) = place.grant_all(true, "y\n");

    assert!(
        text.starts_with("1 repository waits for a person's grant (2 workspaces):"),
        "{text}"
    );
    for text in [&text, &prompt] {
        assert!(text.contains(&format!("\"{URL}\" in 1password")), "{text}");
        assert!(
            text.contains(&format!("\"{other}\" in 1password")),
            "{text}"
        );
    }
    assert_eq!(code, None, "{prompt}");
    assert!(place.waiting().repositories.is_empty());
}

/// Returns the place with the workspaces `cart`, of the repositories `shop`
/// and `billing`, and `find`, of `shop` and `search`. The unit `api` of `shop`
/// reads `cart` in the first and `find` in the second.
pub(super) fn two_combinations(cart: &[(&str, &str, bool)], find: &[(&str, &str, bool)]) -> Place {
    let place = Place::new();
    for (name, second, secrets) in [("cart", "billing", cart), ("find", "search", find)] {
        place.workspace_of(
            name,
            &[("shop", "shop", SANDBOXED), (second, second, UNSANDBOXED)],
        );
        place.secrets(name, "shop", secrets);
    }
    place
}

#[test]
fn a_repository_in_two_combinations_is_printed_and_written_once() {
    let key = "op://acme-staging/shop/key";
    let secrets = [("API_KEY", key, true), ("DATABASE_URL", URL, true)];
    let place = two_combinations(&secrets, &secrets);

    let text = place.listed().to_string();
    let rows = serde_json::to_value(place.listed()).unwrap();
    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    for text in [&text, &prompt] {
        assert_eq!(text.matches(URL).count(), 1, "{text}");
        assert_eq!(text.matches(key).count(), 1, "{text}");
    }
    assert!(
        prompt.contains("\n  \"shop\", for cart and find\n"),
        "{prompt}"
    );
    let rows = rows["repositories"].as_array().unwrap();
    let shown: Vec<_> = rows
        .iter()
        .map(|row| (&row["repository"], row["paths"].as_array().unwrap().len()))
        .collect();
    let named = ["billing", "search", "shop"].map(serde_json::Value::from);
    assert_eq!(shown, [(&named[0], 1), (&named[1], 1), (&named[2], 1)]);
    assert_eq!(place.secret_files().len(), 1);
    assert!(place.waiting().repositories.is_empty());
}

#[test]
fn a_reference_that_differs_between_two_combinations_is_printed_beside_the_first() {
    let other = "op://acme-staging/shop/other-url";
    let place = two_combinations(
        &[("DATABASE_URL", URL, true)],
        &[("DATABASE_URL", other, true)],
    );

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    assert_eq!(prompt.matches(URL).count(), 1, "{prompt}");
    assert_eq!(prompt.matches(other).count(), 1, "{prompt}");
}

#[test]
fn units_of_two_repositories_with_one_name_and_one_reference_are_printed_in_full() {
    let place = Place::new();
    for (name, repository) in [("cart", "shop"), ("mail", "mail")] {
        place.workspace(name, repository, SANDBOXED);
        place.secrets(name, repository, &[("DATABASE_URL", URL, true)]);
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    assert_eq!(prompt.matches(URL).count(), 2, "{prompt}");
}

#[test]
fn units_of_two_workspace_manifests_that_run_in_one_repository_share_one_line() {
    let place = two_combinations(&[], &[]);
    for name in ["cart", "find"] {
        let workspace = place.dir.path().join("mxv").join(name);
        write(
            workspace.join("mxv.toml"),
            "[processes.tool]\nargv = [\"true\"]\ncwd = \"shop\"\nstarmap = \"shop/tool.toml\"\n",
        );
        write(
            workspace.join("shop/tool.toml"),
            spec(&[("DATABASE_URL", URL, true)]),
        );
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    assert_eq!(
        prompt
            .matches("    tool, outside the sandbox, reads DATABASE_URL")
            .count(),
        1,
        "{prompt}"
    );
}

#[test]
fn a_secret_of_a_unit_that_left_the_sandbox_before_says_so_and_the_unit_is_not_asked_about() {
    let place = Place::new();
    place.workspace("cart", "shop", UNSANDBOXED);
    place.grant_permissions();
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    assert!(!prompt.contains("would run"), "{prompt}");
    assert!(
        prompt.contains(&format!(
            "\n  web, outside the sandbox, reads DATABASE_URL from \"{URL}\" in 1password\n"
        )),
        "{prompt}"
    );
    let details = place.listed().showing(RoutineAs::Details).to_string();
    assert!(
        details.contains(
            "\n  web, outside the sandbox, more than it was granted:\n    read DATABASE_URL "
        ),
        "{details}"
    );
}

#[test]
fn the_empty_list_beside_a_skipped_workspace_does_not_say_that_nothing_waits() {
    let place = Place::new();
    assert_eq!(
        place.listed().to_string(),
        "No repository waits for a person's grant of permissions or secrets."
    );
    place.workspace("broken", "broken", "[processes.api\n");

    let text = place.listed().to_string();

    assert!(text.starts_with("Skipped broken: "), "{text}");
    assert!(
        text.ends_with("\nNo repository waits among the workspaces that mxv could check. It left out 1 workspace, which the lines above name."),
        "{text}"
    );
}

#[test]
fn the_list_names_a_workspace_whose_record_cannot_be_read() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    write(place.store().path(&"cart".parse().unwrap()), "{");

    let text = place.listed().to_string();

    assert!(text.starts_with("Skipped cart: "), "{text}");
    assert!(text.contains("It left out 1 workspace"), "{text}");
}

#[test]
fn the_list_names_a_repository_whose_secret_grant_file_cannot_be_read() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let file = place.secret_files().remove(0);
    write(&file, "{");

    let text = place.listed().to_string();

    assert!(
        text.starts_with(&format!(
            "Skipped the secrets of \"shop\" in cart: phase failed with phase::grants::unreadable: the grant file \"{}\" cannot be read: ",
            file.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("It left out the secrets of 1 repository"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
}

#[test]
fn the_list_names_a_workspace_whose_starmap_file_cannot_be_read() {
    let place = Place::new();
    place.workspace("cart", "shop", UNSANDBOXED);
    place.grant_permissions();
    write(
        place.file("cart", "shop", "starmap.toml"),
        "[variables.DATABASE_URL\n",
    );

    let text = place.listed().to_string();

    assert!(text.starts_with("Skipped cart: "), "{text}");
    assert!(text.contains("starmap.toml"), "{text}");
    assert!(text.contains("It left out 1 workspace"), "{text}");
}

#[test]
fn the_question_escapes_a_reference_and_a_file_name() {
    let place = Place::new();
    place.workspace(
        "cart",
        "shop",
        "[processes.api]\nargv = [\"true\"]\nstarmap = \"se\\u202Ecrets.toml\"\npermissions = {}\n",
    );
    let reference = "op://acme-staging/shop\u{202e}/url";
    write(
        place.file("cart", "shop", "se\u{202e}crets.toml"),
        spec(&[("DATABASE_URL", reference, true)]),
    );
    let waiting = place.waiting();
    let one = question(Screen::TESTED, &waiting.repositories);
    let batch = batch_question(Screen::TESTED, &waiting);
    let (one, batch) = (one.detailed.unwrap(), batch.detailed.unwrap());
    let list = place.listed().showing(RoutineAs::Details);

    for text in [one, batch, list.to_string()] {
        assert!(!text.contains('\u{202e}'), "{text:?}");
        assert!(
            text.contains("\"op://acme-staging/shop\\u{202e}/url\" in 1password"),
            "{text}"
        );
        assert!(text.contains("se\\u{202e}crets.toml\" says"), "{text}");
    }
    let row = &serde_json::to_value(&list).unwrap()["repositories"][0]["secrets"][0];
    assert_eq!(row["reference"], reference, "JSON keeps the reference");
}

#[test]
fn a_grant_that_stops_after_the_permission_file_asks_only_for_the_secrets() {
    let place = Place::new();
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);

    // The yes wrote the permission grant, and mxv died.
    place.grant_permissions();

    assert!(place.covered("cart"));
    let (code, prompt) = place.grant_all(true, "y\n");
    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.starts_with(
            "\"shop\" asks for access that leaves its workspace:\n\n  api reads DATABASE_URL "
        ),
        "{prompt}"
    );
    assert!(!prompt.contains("api writes"), "{prompt}");
    assert!(place.waiting().repositories.is_empty());
}

#[test]
fn a_busy_secret_file_stops_the_batch_and_names_the_repository_left() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.workspace("zoo", "zoo", UNSANDBOXED);
    // A first yes makes the secret grant file and its lock, and the file goes.
    let shop = Selected::Named(vec!["cart".parse().unwrap()]);
    let (code, _) = place.grant(&shop, true, "y\n", &place.runs());
    assert_eq!(code, None);
    for file in place.grant_files() {
        fs::remove_file(file).unwrap();
    }
    let locks = fs::read_dir(place.dir.path().join("phase/grants")).unwrap();
    let lock = locks
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".secrets.json.lock"))
        .unwrap();
    let held = fs::OpenOptions::new().append(true).open(&lock).unwrap();
    held.lock().unwrap();

    let refused = super::grant_with(
        &mut |_| true,
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &place.runs().with_lock_wait(Duration::from_millis(20)),
        &place.store(),
        &Selected::All,
    )
    .unwrap_err();
    drop(held);

    let failure = refused.failure();
    assert_eq!(failure.code().as_str(), "mxv::grants::busy");
    let message = failure.to_string();
    assert!(
        message.ends_with("so mxv granted \"mail\", the permissions of \"shop\" and not the secrets of \"shop\", \"zoo\""),
        "{message}"
    );
    assert!(place.covered("mail"));
    assert!(place.covered("cart"));
    assert!(place.secret_files().is_empty());
    assert!(!place.covered("zoo"));
}

#[test]
fn the_question_names_the_repository_and_each_unit_in_plain_words_and_holds_no_hash() {
    let place = Place::new();
    place.workspace(
        "cart",
        "shop",
        &format!("{SANDBOXED}\n[processes.worker]\nargv = [\"true\"]\n"),
    );

    let asked = question(Screen::TESTED, &place.waiting().repositories);

    let short = "\"shop\" asks for access that leaves its workspace:\n\n\
         \x20 worker would run outside the sandbox, with everything your account can reach\n\
         \x20 api writes \"target\", which git could not check\n\n\
         A yes covers every workspace that contains \"shop\", later ones too.\nType d for details.\n\
         Grant this?";
    assert_eq!(asked.text, short);
    let text = asked.detailed.unwrap();
    assert_eq!(
        text,
        format!(
            "Repository \"shop\" (\"/nowhere/shop\"), workspace cart\n\n\
             Needs your yes:\n\
             \x20 worker, nothing granted before:\n\
             \x20   run outside the sandbox, with everything your account can reach\n\
             \x20 api, nothing granted before:\n\
             \x20   write to \"target\" in its checkout\n\n\
             {short}"
        )
    );
    assert!(
        !text
            .split_whitespace()
            .any(|word| word.len() >= 16 && word.chars().all(|c| c.is_ascii_hexdigit())),
        "{text}"
    );
}
