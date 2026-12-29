//! Tests that the lines, the last lines and the failures of a question agree
//! with each other and with what a yes writes. Every reference is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests change the files that the code under test writes"
)]

use std::fs;

use super::list::RoutineAs;
use super::secret_tests::{SANDBOXED, URL, spec, two_combinations};
use super::tests::{Place, UNSANDBOXED};
use super::{Selected, batch_question, grant_with};
use crate::question::ending::Screen;
use crate::testing::write;

#[test]
fn a_secret_of_one_repository_in_two_combinations_has_one_line_and_is_required_when_either_needs_it()
 {
    let place = two_combinations(
        &[("DATABASE_URL", URL, false)],
        &[("DATABASE_URL", URL, true)],
    );

    let list = place.listed().to_string();
    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;

    for text in [&list, &prompt] {
        assert_eq!(text.matches(URL).count(), 1, "{text}");
    }
    let details = place.listed().showing(RoutineAs::Details).to_string();
    let says: Vec<&str> = details
        .lines()
        .filter(|line| line.contains(" says"))
        .collect();
    assert_eq!(says.len(), 1, "{details}");
    assert!(says[0].ends_with("\" says"), "{details}");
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
    for unit in &units {
        write(place.file("cart", "shop", &format!("{unit}.toml")), "");
    }
    place.grant_permissions();
    for unit in &units {
        let reference = format!("op://acme-staging/shop/{unit}");
        write(
            place.file("cart", "shop", &format!("{unit}.toml")),
            spec(&[("KEY", &reference, true)]),
        );
    }

    let prompt = batch_question(Screen::TESTED, &place.waiting()).text;
    let list = place.listed();

    // The question is longer than the screen, so the details stand above its end.
    let (above, end) = prompt.split_once(". In short:\n").unwrap();
    let end = end.replace("\n  ", " ");
    assert!(
        end.starts_with("  11 of 12 units run outside the sandbox: unit-"),
        "{end}"
    );
    assert!(
        end.contains(" and 6 more, which the list above names a yes lets mxv read 12 secrets\n"),
        "{end}"
    );
    let text = list.to_string();
    for unit in &units {
        let line = format!("    {unit}, outside the sandbox, reads KEY from ");
        assert!(text.contains(&line), "{line}: {text}");
        let heading = format!(
            "\n  {unit}, outside the sandbox, more than it was granted:\n    read KEY from "
        );
        assert!(above.contains(&heading), "{heading}: {above}");
    }
    assert!(text.contains("    api reads DATABASE_URL from "), "{text}");
    assert!(
        above.contains("\n  api, more than it was granted:\n    read DATABASE_URL from "),
        "{above}"
    );
    let rows = serde_json::to_value(&list).unwrap();
    for row in rows["repositories"][0]["secrets"].as_array().unwrap() {
        assert_eq!(row["outside_sandbox"], row["unit"] != "api", "{row}");
    }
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
