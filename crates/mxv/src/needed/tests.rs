use super::{no_manifest_line, stopped_reason, unparsed_line};

#[test]
fn an_origin_without_a_manifest_prints_a_control_character_on_its_info_line_escaped() {
    assert_eq!(
        no_manifest_line("github.com/acme/a\nb\u{1b}[2Kc"),
        "info: \"github.com/acme/a\\u{a}b\\u{1b}[2Kc\" has no mxv.toml on its default branch, so mxv follows no needs from it"
    );
}

#[test]
fn a_manifest_that_does_not_parse_prints_a_control_character_on_its_info_line_escaped() {
    assert_eq!(
        unparsed_line("github.com/acme/a\nb", "\"mxv.toml\":1: a\u{1b}[2Kb\nc"),
        "info: \"github.com/acme/a\\u{a}b\" has an mxv.toml on its default branch that does not parse, so mxv follows each of its needs as required: \"mxv.toml\":1: a\\u{1b}[2Kb\\u{a}c"
    );
}

#[test]
fn the_reason_of_a_row_that_the_run_did_not_reach_shows_the_failed_provider_escaped() {
    assert_eq!(
        stopped_reason("github.com/acme/a\nb"),
        "mxv stopped before adding it, because the add of \"github.com/acme/a\\u{a}b\" failed"
    );
}
