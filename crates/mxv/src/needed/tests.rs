use super::no_manifest_line;

#[test]
fn an_origin_without_a_manifest_prints_a_control_character_on_its_info_line_escaped() {
    assert_eq!(
        no_manifest_line("github.com/acme/a\nb\u{1b}[2Kc"),
        "info: \"github.com/acme/a\\u{a}b\\u{1b}[2Kc\" has no mxv.toml on its default branch, so mxv follows no needs from it"
    );
}
