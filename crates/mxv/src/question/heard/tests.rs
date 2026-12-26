use std::io::{BufRead as _, BufReader, Read as _};

use super::Heard;
use crate::question::Question;
use crate::testing::Answers;

/// Reads one line of `typed` in pieces of `size` bytes, and returns it, whether
/// it asks for details and what is left.
fn heard(typed: &str, size: usize) -> (String, bool, String) {
    let mut input = BufReader::with_capacity(size, typed.as_bytes());
    let mut heard = Heard::new(&mut input);
    let mut line = String::new();
    heard.read_line(&mut line).unwrap();
    let asks = heard.asks_for_details();
    let mut left = String::new();
    input.read_to_string(&mut left).unwrap();
    (line, asks, left)
}

#[test]
fn a_d_asks_for_details_and_the_next_line_stays_unread() {
    for size in [1, 3, 64] {
        for typed in ["d\n", " D \r\n"] {
            let (line, asks, left) = heard(&format!("{typed}y\n"), size);
            assert_eq!(
                (line.as_str(), asks, left.as_str()),
                (typed, true, "y\n"),
                "{size}"
            );
        }
    }
    assert!(heard("d", 8).1);
}

#[test]
fn no_other_answer_asks_for_details() {
    let long = format!("d{}\n", " ".repeat(200));
    for typed in ["", "\n", "y\n", "dd\n", "details\n", "n\nd\n", &long] {
        assert!(!heard(typed, 8).1, "{typed:?}");
    }
}

/// Returns a question with details.
fn question() -> Question {
    Question {
        text: "Short.\nGrant this?".to_owned(),
        detailed: Some("Every detail.\n\nShort.\nGrant this?".to_owned()),
    }
}

#[test]
fn a_d_prints_the_details_and_asks_again_and_only_a_yes_is_a_yes() {
    for (typed, expected) in [
        ("d\ny\n", true),
        ("d\nd\nyes\n", true),
        ("d\nn\n", false),
        ("d\n", false),
        ("d\n\n", false),
    ] {
        let mut person = Answers::new(typed);

        assert_eq!(person.ask(&question()), expected, "{typed:?}");

        let shown = person.shown();
        assert!(
            shown.starts_with(
                "Short.\nGrant this? [y/N] Every detail.\n\nShort.\nGrant this? [y/N] "
            ),
            "{shown:?}"
        );
        assert!(!person.unread(), "{typed:?}");
    }
}

#[test]
fn a_d_to_a_question_without_details_is_a_no() {
    let mut person = Answers::new("d\ny\n");

    assert!(!person.ask("Grant this?"));

    assert_eq!(person.shown(), "Grant this? [y/N] ");
    assert!(person.unread());
}
