use super::last_of;

#[test]
fn the_last_five_lines_that_are_not_blank_are_quoted_in_order() {
    assert_eq!(
        last_of("one\ntwo\n\nthree\r\nfour\n  \nfive\nsix\n\n"),
        ["two", "three", "four", "five", "six"]
    );
    assert_eq!(last_of("one\nunfinished"), ["one", "unfinished"]);
    assert!(last_of("\n \n").is_empty());
}
