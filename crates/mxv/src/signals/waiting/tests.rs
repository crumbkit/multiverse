use super::line;

#[test]
fn the_line_names_one_unit_and_says_what_a_second_ctrl_c_does() {
    assert_eq!(
        line(&["db"], true),
        "Waiting up to 5 seconds for docker to finish with db, so that mxv can remove its container. Press Ctrl-C again to stop now."
    );
}

#[test]
fn the_line_names_two_units_as_a_person_lists_them() {
    assert_eq!(
        line(&["db", "cache"], true),
        "Waiting up to 5 seconds for docker to finish with db and cache, so that mxv can remove their containers. Press Ctrl-C again to stop now."
    );
}

#[test]
fn the_line_leaves_out_ctrl_c_when_nobody_can_press_it() {
    assert_eq!(
        line(&["db"], false),
        "Waiting up to 5 seconds for docker to finish with db, so that mxv can remove its container."
    );
}
