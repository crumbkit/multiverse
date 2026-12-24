use super::sentence;
use crate::archive::failure::Finisher;
use crate::question::results_tests::check_text;

#[test]
fn the_warning_of_a_removal_names_the_command_that_ends_the_archive_that_it_left() {
    for (finisher, retired, command) in [
        (
            Finisher::Archive,
            true,
            "`mxv archive --workspace own` finishes it",
        ),
        (Finisher::Repair, true, "`mxv repair own` moves it aside"),
        (Finisher::Repair, false, "`mxv repair own` moves it aside"),
    ] {
        let text = sentence("own", finisher, retired);
        assert!(text.ends_with(command), "{text}");
        assert_eq!(text.contains("can no longer be resumed"), !retired);
        check_text(&text);
    }
}
