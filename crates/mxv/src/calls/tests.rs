use crumbkit::Call;

use super::{archive, dry_run, left_to_person, line, remove, repair, restore, ticked};

#[test]
fn each_command_renders_against_the_command_tree() {
    for (call, expected) in [
        (archive("own"), "mxv archive --workspace own"),
        (restore("own"), "mxv restore own"),
        (repair("own"), "mxv repair own"),
        (dry_run(remove("own")), "mxv remove own --dry-run"),
    ] {
        assert_eq!(line(&call), expected);
    }
    assert_eq!(
        left_to_person(&remove("own"), "all of it"),
        "let a person run `mxv remove own`, because the command deletes all of it"
    );
}

#[test]
fn a_value_is_one_word_of_the_command_and_one_that_cannot_print_leaves_it_without_values() {
    let of = |value: &str| Call::new(&["definition"]).value("repo", value);
    let typed =
        |value: &str| Call::typed(["definition", "--repo", value].map(str::to_owned).to_vec());
    for call in [of("a b"), typed("a b")] {
        assert_eq!(line(&call), "mxv definition --repo 'a b'");
    }
    for value in ["a\nb", "a`b", "a\u{202e}b"] {
        assert_eq!(ticked(&of(value)), "`mxv definition`");
        assert_eq!(ticked(&typed(value)), "`mxv definition`");
    }
}
