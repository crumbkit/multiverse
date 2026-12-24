use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::testing::VALUES;
use super::{git_in, line, pasted};

#[test]
fn a_line_quotes_each_word_so_every_shell_reads_it_back_as_one_word() {
    for value in VALUES {
        let path = PathBuf::from(format!("/w/{value}"));
        let printed = line("git", &[&"-C", &path, &"stash", &value]).unwrap();

        crumbkit_test::check_shell_words(&[(
            &printed,
            &["git", "-C", &format!("/w/{value}"), "stash", value],
        )]);
    }
}

#[test]
fn a_line_leaves_a_plain_word_as_it_is() {
    assert_eq!(
        line("git", &[&"-C", &Path::new("/w/app"), &"stash", &"pop"]).as_deref(),
        Some("git -C /w/app stash pop")
    );
}

#[test]
fn a_word_with_a_control_or_format_character_a_separator_or_a_backtick_gives_no_line() {
    for value in [
        "a\nb",
        "a\u{1b}[2Kb",
        "a\u{200b}b",
        "a\u{2028}b",
        "a\tb",
        "a`b",
    ] {
        assert_eq!(line("git", &[&"log", &value]), None, "{value:?}");
    }
}

#[test]
fn a_path_that_is_not_utf8_gives_no_line() {
    let path = Path::new(OsStr::from_bytes(b"/w/\xff"));

    assert_eq!(line("git", &[&"-C", &path]), None);
}

#[test]
fn a_pasted_line_is_between_backticks_and_no_line_gives_the_words_instead() {
    assert_eq!(pasted(Some("git log".to_owned()), "git log"), "`git log`");
    assert_eq!(
        pasted(None, "git log in the checkout"),
        "git log in the checkout"
    );
}

#[test]
fn a_directory_that_no_line_prints_stands_in_quotation_marks_with_its_escapes() {
    let shown = |dir: &str| git_in(Path::new(dir), &[&"stash", &"pop"], "", "stash pop");
    assert_eq!(
        shown("/w/a`b\n\"c"),
        "git stash pop in \"/w/a\\u{60}b\\u{a}\\\"c\""
    );
    assert_eq!(
        shown("/w/Jane's notes"),
        "`git -C '/w/Jane'\\''s notes' stash pop`"
    );
}

#[test]
fn a_punctuated_value_is_one_word_of_a_line() {
    for value in ["a;echo two", "a\\';echo two;#"] {
        let printed = line("git", &[&"log", &value]).unwrap();
        crumbkit_test::check_shell_words(&[(&printed, &["git", "log", value])]);
    }
}
