use super::{lines, listed};

#[test]
fn a_question_keeps_its_line_feeds_and_escapes_every_other_control_and_format_character() {
    assert_eq!(
        lines("Delete era\u{1b}[2Kse,\r\n  co\u{200b}py and re\u{202e}verse?\n"),
        "Delete era\\u{1b}[2Kse,\\u{d}\n  co\\u{200b}py and re\\u{202e}verse?\n"
    );
}

#[test]
fn a_question_whose_texts_are_escaped_already_is_unchanged() {
    let question = "Delete co\\u{200b}py and café?\nIt stays.";
    assert_eq!(lines(question), question);
}

#[test]
fn a_list_escapes_a_line_feed_in_each_text() {
    assert_eq!(
        listed(&["fe\ned".to_owned(), "target".to_owned()]),
        "fe\\u{a}ed, target"
    );
}
