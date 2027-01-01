use super::{LOG_BUDGET, document_bytes, format_line, printed_bytes};
use crate::rows::LogLine;

/// Texts that hold each kind of character that printing makes longer.
const TEXTS: [&str; 8] = [
    "",
    "plain",
    "\"quoted\" \\ back",
    "\u{1b}[31mred\u{1b}[0m\ttab\u{0}",
    "\u{200b}\u{2028}\u{fe0f}\u{2800}\u{85}",
    "\u{e0001}\u{e007f}\u{1f980} \u{e9}\u{4e2d}",
    "\u{fffd}\r",
    "a\tb\u{8}\u{c}\u{1}\u{7f}\n\"\\",
];

#[test]
fn a_line_costs_exactly_the_bytes_that_logs_prints_for_it() {
    for text in TEXTS {
        for json in [false, true] {
            let line = format_line(&LogLine::new(text.to_owned()), json);
            assert_eq!(
                printed_bytes(text, json.then(document_bytes)),
                line.len(),
                "{text:?} {json}"
            );
        }
    }
}

#[test]
fn twenty_thousand_short_lines_fit_in_the_output_as_json() {
    let cost = 20_000 * printed_bytes("ok", Some(document_bytes()));
    assert_eq!(cost, 920_000);
    assert!(cost < LOG_BUDGET);
}
