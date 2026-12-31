use super::Masks;
use crate::redacted::Redacted;

/// Returns `text` with `secrets` hidden.
fn hide(secrets: &[&str], text: &str) -> String {
    Masks::of(
        secrets
            .iter()
            .map(|secret| Redacted::new((*secret).to_owned())),
    )
    .hide(text)
}

#[test]
fn each_known_value_is_hidden_wherever_it_stands() {
    assert_eq!(
        hide(
            &["hunter2", "s3cr3t"],
            "key=hunter2; xhunter2x \"s3cr3t\"\nhunter2\n"
        ),
        "key=<secret>; x<secret>x \"<secret>\"\n<secret>\n"
    );
    assert_eq!(hide(&["clé"], "é clé é"), "é <secret> é");
}

#[test]
fn values_that_overlap_leave_no_part_of_either() {
    assert_eq!(hide(&["abcd", "cdef"], "-abcdef-"), "-<secret>-");
    assert_eq!(hide(&["abab"], "-ababab-"), "-<secret>-");
    assert_eq!(hide(&["pass", "password1"], "password1"), "<secret>");
    // A value that is part of the mask changes no mask.
    assert_eq!(hide(&["hunter2", "secret"], "hunter2"), "<secret>");
}

#[test]
fn a_value_of_several_lines_is_hidden_whole_and_line_by_line() {
    let key = "-----BEGIN KEY-----\nMIIEvQIBADANBg\nabc=\n-----END KEY-----\n";

    assert_eq!(
        hide(&[key], &format!("key {key}read")),
        "key <secret>\nread"
    );
    assert_eq!(
        hide(&[key], "MIIEvQIBADANBg\r\n-----END KEY-----\r\n"),
        "<secret>\r\n<secret>\r\n"
    );
    assert_eq!(
        hide(&[key], "\"-----BEGIN KEY-----\\nMIIEvQIBADANBg\\n"),
        "\"<secret>\\n<secret>\\n"
    );
}

#[test]
fn white_space_around_a_value_does_not_count_and_an_empty_value_hides_nothing() {
    assert_eq!(hide(&["hunter2\n"], "hunter2."), "<secret>.");
    assert_eq!(hide(&["", " \n"], "a b\n"), "a b\n");
}

#[test]
fn the_login_of_a_url_is_left_out_also_when_mxv_does_not_know_it() {
    assert_eq!(
        hide(
            &[],
            "dial postgres://api:other%40pw@db.example.com/orders failed"
        ),
        "dial postgres://db.example.com/orders failed"
    );
    assert_eq!(
        hide(&["hunter2"], "dial redis://:hunter2@127.0.0.1:6379/0"),
        "dial redis://127.0.0.1:6379/0"
    );
}

#[test]
fn the_start_of_a_value_that_the_end_of_the_text_cuts_off_is_hidden_from_8_bytes_on() {
    let secret = "fake-client-secret";
    let key = "-----BEGIN KEY-----\nMIIEvQIBADANBg\n-----END KEY-----\n";

    assert_eq!(
        hide(&[secret], "ready\nkey=fake-client-sec"),
        "ready\nkey=<secret>"
    );
    assert_eq!(hide(&[key], "-----BEGIN KEY-----\nMII"), "<secret>");
    assert_eq!(hide(&["clé-secrète"], "x clé-secrè"), "x <secret>");
    // Seven bytes are as likely to be other text.
    assert_eq!(hide(&[secret], "key=fake-cl"), "key=fake-cl");
    // A line that ends is whole, so nothing of it is lost.
    assert_eq!(hide(&[secret], "fake-client-sec\n"), "fake-client-sec\n");
}
