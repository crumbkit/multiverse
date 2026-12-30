use clap::CommandFactory as _;
use crumbkit::{DryRun, Run, Sink, ViewFlags};

use super::{document_bytes, printed_bytes};
use crate::cli::{Cli, TOOL};
use crate::processes::LOGS;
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

/// Returns how many bytes crumbkit prints for the log line `text`, besides
/// what an open stream prints before its first line.
fn printed(text: &str, json: bool) -> usize {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut sink = Sink::new(&mut out, &mut err);
    let run = Run::new_to(
        &mut sink,
        ViewFlags::new().json(json),
        DryRun::default(),
        Cli::command(),
        &TOOL,
        ["mxv", "logs", "web"],
    )
    .unwrap();
    let mut streaming = crumbkit::stream_to(&mut sink, run, LOGS).unwrap();
    let before = streaming.budget();
    assert!(streaming.item(&LogLine::new(text.to_owned())).is_continue());
    before - streaming.budget()
}

#[test]
fn a_line_costs_exactly_the_bytes_that_crumbkit_prints_for_it() {
    for text in TEXTS {
        for json in [false, true] {
            assert_eq!(
                printed_bytes(text, json.then(document_bytes)),
                printed(text, json),
                "{text:?} {json}"
            );
        }
    }
}

#[test]
fn twenty_thousand_short_lines_fit_in_the_output_as_json() {
    let cost = 20_000 * printed_bytes("ok", Some(document_bytes()));
    assert_eq!(cost, 920_000);
    assert!(cost < Run::DEFAULT_BUDGET);
}
