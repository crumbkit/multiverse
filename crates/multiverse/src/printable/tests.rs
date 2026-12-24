use super::{FORMAT, in_quotes, printable};

#[test]
fn each_format_character_and_each_line_separator_is_escaped() {
    let cases = [
        ('\u{ad}', "a\\u{ad}b"),
        ('\u{61c}', "a\\u{61c}b"),
        ('\u{200b}', "a\\u{200b}b"),
        ('\u{200c}', "a\\u{200c}b"),
        ('\u{200d}', "a\\u{200d}b"),
        ('\u{2060}', "a\\u{2060}b"),
        ('\u{feff}', "a\\u{feff}b"),
        ('\u{e0001}', "a\\u{e0001}b"),
        ('\u{e0041}', "a\\u{e0041}b"),
        ('\u{2028}', "a\\u{2028}b"),
        ('\u{2029}', "a\\u{2029}b"),
    ];
    let shown: Vec<String> = cases
        .iter()
        .map(|(character, _)| printable(&format!("a{character}b")))
        .collect();
    let expected: Vec<&str> = cases.iter().map(|&(_, escaped)| escaped).collect();

    assert_eq!(shown, expected);
}

#[test]
fn each_control_character_and_each_bidi_control_is_still_escaped() {
    assert_eq!(
        printable("a\u{1b}[2J\tb\u{9b}c"),
        "a\\u{1b}[2J\\u{9}b\\u{9b}c"
    );
    for point in (0x200e..=0x200f)
        .chain(0x202a..=0x202e)
        .chain(0x2066..=0x2069)
    {
        let character = char::from_u32(point).unwrap();
        assert_eq!(
            printable(&format!("a{character}b")),
            format!("a\\u{{{point:x}}}b")
        );
    }
}

#[test]
fn a_value_ends_where_its_quotation_marks_end() {
    for (text, shown) in [
        ("dist/a b", r#""dist/a b""#),
        ("a\" b", r#""a\" b""#),
        ("a\\\" b", r#""a\\\" b""#),
        ("a\\", r#""a\\""#),
        ("a `b`", r#""a \u{60}b\u{60}""#),
        ("a\nb\u{202e}c\u{200b}", r#""a\u{a}b\u{202e}c\u{200b}""#),
    ] {
        assert_eq!(in_quotes(text), shown);
    }
}

/// The emoji is a thumb with a skin tone, a sequence without a joiner.
#[test]
fn letters_marks_and_emoji_print_unchanged() {
    for text in ["copy", "é", "e\u{301}", "界", "🦀", "👍🏽", "a b-c_d.e\\f"] {
        assert_eq!(printable(text), text);
    }
}

#[test]
fn the_table_is_sorted_and_its_ranges_do_not_overlap() {
    for &(first, last) in FORMAT {
        assert!(first <= last, "{first:x}..{last:x}");
    }
    for (&(_, last), &(next, _)) in FORMAT.iter().zip(FORMAT.iter().skip(1)) {
        assert!(last < next, "{last:x} is not below {next:x}");
    }
}

#[test]
fn both_ends_of_each_range_are_escaped() {
    for &(first, last) in FORMAT {
        for point in [first, last] {
            let character = char::from_u32(point).unwrap();
            assert_eq!(
                printable(&character.to_string()),
                format!("\\u{{{point:x}}}")
            );
        }
    }
}
