use super::Repairs;
use crate::question::results_tests::check_text;

#[test]
fn the_broken_records_that_a_clean_leaves_point_at_the_lists_that_give_their_steps() {
    let repairs = Repairs {
        broken: vec!["own".to_owned(), "a`b".to_owned()],
        ..Repairs::default()
    };
    let [line] = repairs.person_lines().try_into().unwrap();
    assert_eq!(
        line,
        "mxv clean leaves 2 broken records to a person: \"own\", \"a\\u{60}b\". `mxv list` and `mxv list --archived` give the next steps of each."
    );
    check_text(&line);
}
