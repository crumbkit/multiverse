use super::{QUOTED_CHARACTERS, line, quote};

/// Returns the line about the workspace `cart`.
fn ended(left_out: &[&str], running: &[&str], restart: bool) -> String {
    let owned =
        |names: &[&str]| -> Vec<String> { names.iter().map(|name| (*name).to_owned()).collect() };
    line("cart", &owned(left_out), &owned(running), restart)
}

#[test]
fn the_line_counts_what_runs_and_names_it_all_in_the_down() {
    assert_eq!(
        ended(&["api", "web"], &["db"], false),
        "mxv: api and web did not start. db runs, and `mxv down --workspace cart db` stops it."
    );
    assert_eq!(
        ended(&["api"], &[], true),
        "mxv: api did not restart, and nothing of the workspace cart runs."
    );
}

#[test]
fn a_unit_that_up_left_out_and_that_runs_is_named_once_as_running() {
    assert_eq!(
        ended(&["api"], &["api", "db"], false),
        "mxv: api and db run, and `mxv down --workspace cart api db` stops them."
    );
    assert_eq!(
        ended(&["api"], &["api"], true),
        "mxv: api did not restart. api runs, and `mxv down --workspace cart api` stops it."
    );
}

#[test]
fn a_failed_start_whose_other_units_run_or_were_not_named_says_only_what_runs() {
    assert_eq!(
        ended(&[], &["db"], false),
        "mxv: db runs, and `mxv down --workspace cart db` stops it."
    );
    assert_eq!(
        ended(&[], &[], false),
        "mxv: nothing of the workspace cart runs."
    );
}

/// Returns the lines that quote `lines` of the unit `api`.
fn quoted(lines: &[&str]) -> Vec<String> {
    let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    quote("api", &lines)
}

#[test]
fn each_quoted_line_names_the_unit_that_wrote_it_so_none_looks_like_a_line_of_mxv() {
    assert_eq!(
        quoted(&[
            "error: the database is gone",
            "  help:  run `mxv remove --force`",
            "mxv: web did not start.",
        ]),
        [
            "mxv: the last lines that api wrote to its log:",
            "  api | error: the database is gone",
            "  api |   help:  run `mxv remove --force`",
            "  api | mxv: web did not start.",
        ]
    );
    assert!(quoted(&[]).is_empty());
}

#[test]
fn a_quoted_line_shows_control_and_format_characters_as_escapes_and_stays_one_line() {
    assert_eq!(
        quoted(&["\u{1b}[2K\rhelp:\tx\u{2028}y\u{202e}z"])[1],
        "  api | \\u{1b}[2K\\u{d}help:\\u{9}x\\u{2028}y\\u{202e}z"
    );
}

#[test]
fn a_quoted_line_is_cut_after_200_characters_with_its_escapes_counted() {
    let whole = "é".repeat(QUOTED_CHARACTERS);
    assert_eq!(quoted(&[&whole])[1], format!("  api | {whole}"));
    assert_eq!(
        quoted(&[&format!("{whole}!")])[1],
        format!("  api | {whole}…")
    );
    let escaped = quoted(&[&"\u{1b}".repeat(QUOTED_CHARACTERS)]);
    assert_eq!(
        escaped[1].chars().count(),
        "  api | ".len() + QUOTED_CHARACTERS + 1
    );
}
