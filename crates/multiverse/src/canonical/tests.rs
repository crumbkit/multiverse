use serde_json::{Value, json};

use std::collections::BTreeMap;

use super::{Unrepresentable, canonical, digest, digest_of, sha256};

fn parsed(text: &str) -> Value {
    match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => panic!("the test's JSON does not parse: {error}"),
    }
}

#[test]
fn members_sort_by_the_utf16_code_units_of_their_names_as_rfc_8785_section_3_2_3_shows() {
    // RFC 8785's sorting example, without its numbers, whose members sort
    // as the RFC prints them.
    let value = parsed(
        r#"{"\u20ac": "Euro Sign", "\r": "Carriage Return", "\ufb33": "Hebrew Letter Dalet With Dagesh", "1": "One", "\ud83d\ude00": "Emoji: Grinning Face", "\u0080": "Control", "\u00f6": "Latin Small Letter O With Diaeresis"}"#,
    );
    let expected = concat!(
        "{\"\\r\":\"Carriage Return\",",
        "\"1\":\"One\",",
        "\"\u{80}\":\"Control\",",
        "\"\u{f6}\":\"Latin Small Letter O With Diaeresis\",",
        "\"\u{20ac}\":\"Euro Sign\",",
        "\"\u{1f600}\":\"Emoji: Grinning Face\",",
        "\"\u{fb33}\":\"Hebrew Letter Dalet With Dagesh\"}",
    );
    assert_eq!(canonical(&value).as_deref(), Ok(expected));
}

#[test]
fn a_member_name_above_the_basic_plane_sorts_by_its_surrogates_before_a_high_basic_one() {
    // U+1F600 is the surrogates D83D DE00, which sort before U+FB33,
    // although its code point is larger.
    let value = json!({"\u{fb33}": 1, "\u{1f600}": 2});
    assert_eq!(
        canonical(&value).as_deref(),
        Ok("{\"\u{1f600}\":2,\"\u{fb33}\":1}")
    );
}

#[test]
fn strings_escape_as_rfc_8785_section_3_2_2_2_shows() {
    // RFC 8785's string example: only '"', '\' and the control characters
    // are escaped, the short forms where JSON has them and lowercase hex
    // otherwise, and '/' and the non-ASCII characters are written as they
    // are.
    let value = parsed(r#""\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/""#);
    assert_eq!(
        canonical(&value).as_deref(),
        Ok("\"\u{20ac}$\\u000f\\nA'B\\\"\\\\\\\\\\\"/\"")
    );
    let controls = Value::String("\u{8}\t\n\u{c}\r\u{1f}\u{7f}".to_owned());
    assert_eq!(
        canonical(&controls).as_deref(),
        Ok("\"\\b\\t\\n\\f\\r\\u001f\u{7f}\"")
    );
}

#[test]
fn nested_values_print_with_no_whitespace_and_arrays_keep_their_order() {
    let value = parsed(
        r#"{ "b": [ 3, 1, { "z": null, "a": true } ], "a": { "y": false, "x": "" }, "c": -7 }"#,
    );
    assert_eq!(
        canonical(&value).as_deref(),
        Ok(r#"{"a":{"x":"","y":false},"b":[3,1,{"a":true,"z":null}],"c":-7}"#)
    );
}

#[test]
fn integers_up_to_the_largest_exact_double_print_and_larger_ones_or_fractions_are_refused() {
    let largest = 9_007_199_254_740_991_i64;
    assert_eq!(
        canonical(&json!([largest, -largest, 0])).as_deref(),
        Ok("[9007199254740991,-9007199254740991,0]")
    );
    assert_eq!(
        canonical(&json!([largest + 1])),
        Err(Unrepresentable::LargeInteger)
    );
    assert_eq!(
        canonical(&json!({"a": [1.5]})),
        Err(Unrepresentable::Fraction)
    );
    assert_eq!(canonical(&parsed("2.0")), Err(Unrepresentable::Fraction));
}

#[test]
fn the_digest_is_the_sha256_of_the_canonical_text_and_ignores_the_order_of_members() {
    let first = parsed(r#"{"b": 1, "a": [true]}"#);
    let second = parsed(r#"{"a": [true], "b": 1}"#);
    assert_eq!(digest(&first), digest(&second));
    assert_eq!(digest(&first), Ok(sha256(br#"{"a":[true],"b":1}"#)));
    assert_ne!(digest(&first), digest(&parsed(r#"{"a": [true], "b": 2}"#)));
}

#[test]
fn a_sha256_prints_with_its_algorithm_and_lowercase_hex() {
    assert_eq!(
        sha256(b"abc"),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn the_digest_of_a_serializable_value_is_the_digest_of_its_json_form() {
    #[derive(serde::Serialize)]
    struct Row {
        b: u32,
        a: Vec<bool>,
    }
    let row = Row {
        b: 1,
        a: vec![true],
    };
    assert_eq!(digest_of(&row), digest(&json!({"a": [true], "b": 1})));
    let mut keyed: BTreeMap<(u8, u8), u8> = BTreeMap::new();
    keyed.insert((1, 2), 3);
    assert_eq!(digest_of(&keyed), Err(Unrepresentable::NotJson));
}
