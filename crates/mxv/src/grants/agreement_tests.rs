//! Tests that the lines, the last lines and the failures of a question agree
//! with each other and with what a yes writes. Every reference is made up.

use std::fs;
use std::path::PathBuf;

use multiverse::Error;

use super::secret_tests::{SANDBOXED, URL, spec, two_sets};
use super::tests::{Place, UNSANDBOXED};
use super::{Selected, batch_question, grant_with};
use crate::question::ending::Screen;
use crate::run_failures::Partly;
use crate::testing::write;

#[test]
fn a_secret_that_only_the_later_set_requires_has_a_line_of_its_own_and_counts() {
    let place = two_sets(
        &[("DATABASE_URL", URL, false)],
        &[("DATABASE_URL", URL, true)],
    );

    let list = place.listed().to_string();
    let prompt = batch_question(Screen::TESTED, &place.waiting());

    for text in [&list, &prompt] {
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(URL)).collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with("; it starts without it"), "{text}");
        assert!(lines[1].ends_with("\" says"), "{text}");
        assert!(!text.contains("listed above for"), "{text}");
    }
    assert!(
        prompt.contains("a yes lets mxv read 2 secrets."),
        "{prompt}"
    );
}

#[test]
fn each_secret_of_a_unit_outside_the_sandbox_says_so_when_the_last_lines_leave_the_unit_out() {
    let place = Place::new();
    let units: Vec<String> = (0..11).map(|index| format!("unit-{index}")).collect();
    let mut manifest = SANDBOXED.to_owned();
    for unit in &units {
        manifest.push_str(&format!(
            "[processes.{unit}]\nargv = [\"true\"]\nstarmap = \"{unit}.toml\"\n"
        ));
    }
    place.workspace("cart", "shop", &manifest);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.grant_permissions();
    for unit in &units {
        let reference = format!("op://acme-staging/shop/{unit}");
        write(
            place.file("cart", "shop", &format!("{unit}.toml")),
            spec(&[("KEY", &reference, true)]),
        );
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting());
    let list = place.listed();

    assert!(prompt.contains(" of them outside the sandbox, which the list above names"));
    for text in [&prompt, &list.to_string()] {
        for unit in &units {
            let line = format!("    {unit}, outside the sandbox, reads KEY from ");
            assert!(text.contains(&line), "{line}: {text}");
        }
        assert!(text.contains("    api reads DATABASE_URL from "), "{text}");
    }
    let rows = serde_json::to_value(&list).unwrap();
    for row in rows["repositories"][0]["secrets"].as_array().unwrap() {
        assert_eq!(row["outside_sandbox"], row["unit"] != "api", "{row}");
    }
}

#[test]
fn the_line_of_secrets_listed_above_names_their_units_and_marks_those_outside_the_sandbox() {
    let shop =
        format!("{SANDBOXED}\n[processes.worker]\nargv = [\"true\"]\nstarmap = \"worker.toml\"\n");
    let place = Place::new();
    for (name, second) in [("cart", "billing"), ("find", "search")] {
        let checkouts = [("shop", "shop", &*shop), (second, second, UNSANDBOXED)];
        place.workspace_of(name, &checkouts);
        let key = "op://acme-staging/shop/key";
        let secrets = [("API_KEY", key, true), ("DATABASE_URL", URL, true)];
        place.secrets(name, "shop", &secrets);
        write(place.file(name, "shop", "worker.toml"), spec(&secrets[..1]));
    }

    let list = place.listed().to_string();
    let prompt = batch_question(Screen::TESTED, &place.waiting());

    for text in [list, prompt] {
        assert!(
            text.contains("    and the 3 secrets listed above for \"billing+shop\": 2 for shop-api; 1 for shop-worker, outside the sandbox\n"),
            "{text}"
        );
    }
}

/// Returns the place with two workspaces of `billing` and `shop`. In `cart`
/// the checkout of `shop` declares the unit `shop-api` inside the sandbox, and
/// in `cart2` the workspace's own manifest declares one outside it.
fn one_name_from_two_files() -> Place {
    let place = Place::new();
    let jobs = "[processes.jobs]\nargv = [\"true\"]\npermissions = {}\n";
    let billing = ("billing", "billing", jobs);
    place.workspace_of("cart", &[billing, ("shop", "shop", SANDBOXED)]);
    place.workspace_of("cart2", &[billing, ("shop", "shop", "")]);
    write(
        place.dir.path().join("mxv/cart2/mxv.toml"),
        "[processes.shop-api]\nargv = [\"true\"]\ncwd = \"shop\"\n",
    );
    place
}

#[test]
fn the_last_lines_leave_out_a_unit_outside_the_sandbox_whose_permissions_the_list_lacks() {
    let place = one_name_from_two_files();

    let prompt = batch_question(Screen::TESTED, &place.waiting());

    assert!(prompt.contains("for cart and cart2"), "{prompt}");
    assert!(prompt.contains("write to \"target\""), "{prompt}");
    assert!(!prompt.contains("outside the sandbox"), "{prompt}");
}

#[test]
fn two_units_of_one_name_whose_secrets_are_listed_each_have_their_own_mark() {
    let place = one_name_from_two_files();
    for name in ["cart", "cart2"] {
        place.secrets(name, "shop", &[("DATABASE_URL", URL, true)]);
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting());

    assert_eq!(
        prompt.matches("    shop-api reads DATABASE_URL").count(),
        1,
        "{prompt}"
    );
    assert_eq!(
        prompt
            .matches("    shop-api, outside the sandbox, reads DATABASE_URL")
            .count(),
        1,
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "In short:\n  shop-api of \"billing+shop\", outside the sandbox, reads 1 secret\n"
        ),
        "{prompt}"
    );
    assert!(
        prompt.contains("  shop-api of \"billing+shop\", in the sandbox, reads 1 secret\n"),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "1 of 3 units would run outside the sandbox, and a yes lets mxv read 2 secrets."
        ),
        "{prompt}"
    );
}

#[test]
fn a_second_secret_grant_that_fails_counts_the_secrets_of_the_first() {
    let place = one_name_from_two_files();
    let two = [
        ("API_KEY", "op://acme-staging/shop/key", true),
        ("DATABASE_URL", URL, true),
    ];
    place.secrets("cart", "shop", &two);
    place.secrets("cart2", "shop", &two[..1]);
    let waiting = place.waiting();
    let mut writes = 0;

    let stopped = waiting.repositories[0].grant_with(&mut |_| {
        writes += 1;
        let path = PathBuf::from("/nowhere/lock");
        if writes < 3 {
            Ok(())
        } else {
            Err(Error::GrantsBusy { path })
        }
    });

    let first = Partly {
        permissions: true,
        secrets: 2,
        rest: 1,
    };
    assert_eq!(stopped.unwrap_err().first, first);
}

#[test]
fn a_grant_file_that_cannot_be_written_names_what_was_granted_before_it() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("cart", "shop", SANDBOXED);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.workspace("zoo", "zoo", UNSANDBOXED);
    place.block_secret_lock("cart");

    let refused = grant_with(
        &mut |_| true,
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &place.runs(),
        &place.store(),
        &Selected::All,
    )
    .unwrap_err();

    let failure = refused.failure();
    let message = failure.to_string();
    assert!(message.contains(".secrets.json.lock\""), "{message}");
    assert!(
        message.ends_with("; mxv granted \"mail\", the permissions of \"shop\" and did not finish granting the secrets of \"shop\", \"zoo\""),
        "{message}"
    );
    assert!(place.covered("mail") && place.covered("cart") && !place.covered("zoo"));
}

impl Place {
    /// Puts a directory where the lock of the secret grant of the workspace
    /// `name` belongs, so that the grant cannot be written, with no grant on
    /// disk.
    fn block_secret_lock(&self, name: &str) {
        let selected = Selected::Named(vec![name.parse().unwrap()]);
        let (code, _) = self.grant(&selected, true, "y\n", &self.runs());
        assert_eq!(code, None);
        let file = self.secret_files().remove(0);
        for file in self.grant_files() {
            fs::remove_file(file).unwrap();
        }
        let lock = file.with_extension("json.lock");
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
    }
}
