//! Tests that the lines, the last lines and the failures of a question agree
//! with each other and with what a yes writes. Every reference is made up.

use std::fs;

use super::secret_tests::{URL, two_combinations};
use super::tests::{API, Place};
use super::{Selected, batch_question, grant_with};
use crate::question::ending::Screen;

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
        assert_eq!(text.matches("DATABASE_URL").count(), 1, "{text}");
    }
    let details = place.listed().verbose(true).to_string();
    let says: Vec<&str> = details
        .lines()
        .filter(|line| line.contains("starmap.toml\" says"))
        .collect();
    // billing, search, and shop (once, required)
    assert_eq!(says.len(), 3, "{details}");
    assert!(
        says.iter().all(|line| line.ends_with("\" says")),
        "{details}"
    );
}

#[test]
fn a_grant_file_that_cannot_be_written_names_what_was_granted_before_it() {
    let place = Place::new();
    place.secret_workspace("mail", "mail");
    place.workspace("cart", "shop", API);
    place.secrets("cart", "shop", &[("DATABASE_URL", URL, true)]);
    place.secret_workspace("zoo", "zoo");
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
        message.ends_with("; mxv granted \"mail\" and did not finish granting \"shop\", \"zoo\""),
        "{message}"
    );
    assert!(place.covered("mail") && !place.covered("cart") && !place.covered("zoo"));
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
