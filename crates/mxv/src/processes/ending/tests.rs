use super::line;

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
