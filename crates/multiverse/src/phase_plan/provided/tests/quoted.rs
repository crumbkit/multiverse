//! The messages of refused and skipped binds whose values hold quotation marks
//! and backticks.

use super::{Built, origins_with, variable, with_needs};
use crate::runs::ProcessNote;

/// A value with backticks and a quotation mark, as a TOML basic string holds it.
const VALUE: &str = "x`y\\\"z `q` w";

/// The parts of [`VALUE`] that no message may show as they are.
const RAW: [&str; 3] = ["x`", "y\"z", "`q"];

/// Fails when `text` shows a part of [`VALUE`] as it is, or leaves the value
/// out.
fn assert_quoted(text: &str) {
    for part in RAW {
        assert!(!text.contains(part), "{part:?}: {text}");
    }
    assert!(text.contains("z \\u{60}q\\u{60} w"), "{text}");
}

/// Returns the sentences of the notes of `built`.
fn notes(built: &Built) -> Vec<String> {
    let notes = built.notes.get("shelf-web").into_iter().flatten();
    notes
        .map(|note: &ProcessNote| note.message().to_owned())
        .collect()
}

#[test]
fn a_refused_bind_shows_each_value_that_a_starmap_file_holds_in_quotation_marks() {
    for bind in [
        format!(r#"{{ provided = "multiverse/url", app = "{VALUE}" }}"#),
        format!(r#"{{ provided = "multiverse/url", app = "{VALUE}/api" }}"#),
        format!(r#"{{ provided = "multiverse/url", app = "catalogue/{VALUE}" }}"#),
        format!(r#"{{ provided = "multiverse/port", app = "catalogue/api", port = "{VALUE}" }}"#),
        format!(r#"{{ provided = "multiverse/url", process = "{VALUE}" }}"#),
        format!(r#"{{ provided = "multiverse/url", need = "{VALUE}" }}"#),
        format!(r#"{{ provided = "multiverse/url", app = "catalogue/api", process = "{VALUE}" }}"#),
    ] {
        let spec = variable("CATALOGUE_URL", &bind, false);
        let (built, granted) = with_needs(&spec, "", origins_with("catalogue"));
        for failure in [built.err(), granted.err()] {
            let failure = failure.unwrap_or_else(|| panic!("{bind} is admitted"));
            for part in RAW {
                assert!(
                    !failure.message.contains(part),
                    "{bind}: {}",
                    failure.message
                );
            }
            if !bind.contains("app = \"catalogue/api\", process") {
                assert_quoted(&failure.message);
            }
        }
    }
}

#[test]
fn a_skipped_bind_shows_the_checkout_that_it_names_in_quotation_marks() {
    let bind = format!(r#"{{ provided = "multiverse/url", app = "{VALUE}/api" }}"#);
    let spec = variable("CATALOGUE_URL", &bind, true);

    let (built, _) = with_needs(&spec, "", origins_with("catalogue"));

    let notes = notes(&built.unwrap());
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_quoted(&notes[0]);
}

#[test]
fn a_bind_shows_the_origin_of_its_need_in_quotation_marks() {
    let origin = "git@example.invalid:other shelf's list";
    let needs = format!("[needs.other]\nrepo = \"{origin}\"\nfrom = \"http\"\n");
    let bind = r#"{ provided = "multiverse/url", need = "other" }"#;

    let refused = variable("OTHER_URL", bind, false);
    let (built, granted) = with_needs(&refused, &needs, origins_with("catalogue"));
    let skipped = variable("OTHER_URL", bind, true);
    let (left, _) = with_needs(&skipped, &needs, origins_with("catalogue"));

    let shown = format!("\"{origin}\"");
    let mut texts = notes(&left.unwrap());
    assert_eq!(texts.len(), 1, "{texts:?}");
    texts.push(built.err().unwrap().message);
    texts.push(granted.unwrap_err().message);
    for text in texts {
        assert!(text.contains(&shown), "{text}");
        assert_eq!(text.matches("shelf's").count(), 1, "{text}");
    }
}
