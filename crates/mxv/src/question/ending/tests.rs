use super::{Screen, brief, ending, fits, on_one_row, width, wrapped};

/// The line with the number and the words that ask, as a question has them.
const LAST: &str = "A yes allows 8 things.\nAllow them?";

/// Returns `count` entries, each with a short name and `text` in short.
fn entries(count: usize, text: &str) -> Vec<String> {
    let entry = |index| format!("entry {index}: {}", brief(text));
    (0..count).map(entry).collect()
}

/// Returns the words for the entries that an ending leaves out.
fn rest(left: usize) -> String {
    format!("and {left} more")
}

#[test]
fn an_ending_fits_a_terminal_of_each_width_with_plain_and_with_wide_letters() {
    for columns in [80, 60, 40] {
        for text in [
            "shelf ".repeat(20),
            "本棚".repeat(50),
            "b\u{200b}".repeat(40),
        ] {
            for count in [1, 3, 8, 10, 11, 40] {
                let screen = Screen::of(Some((columns, 24)));

                let shown = ending(screen, &entries(count, &text), rest, LAST);

                let rows = screen.rows_of(&format!("{shown} [y/N] "));
                assert!(rows <= 20, "{columns} columns, {rows} rows:\n{shown}");
                assert!(shown.starts_with("In short:\n  entry 0: \""), "{shown}");
                assert!(shown.ends_with(&format!("\n{LAST}")), "{shown}");
                let named = shown.matches("  entry ").count();
                assert_eq!(
                    shown.contains(&format!("  and {} more\n", count - named)),
                    named < count,
                    "{shown}"
                );
                assert!(named <= if count > 10 { 5 } else { count }, "{shown}");
            }
        }
    }
}

#[test]
fn an_ending_without_room_for_an_entry_is_the_line_with_the_number() {
    let screen = Screen::of(Some((40, 6)));

    assert_eq!(ending(screen, &entries(3, "shelf"), rest, LAST), LAST);
}

#[test]
fn a_terminal_that_gives_no_size_counts_as_40_columns_and_24_rows() {
    for size in [None, Some((0, 0))] {
        let screen = Screen::of(size);

        assert_eq!((screen.columns, screen.rows), (40, 24), "{size:?}");
    }
}

#[test]
fn a_long_text_shows_its_start_its_end_and_its_length() {
    assert_eq!(brief("shelf"), "\"shelf\"");
    assert_eq!(
        brief(&format!("first {} last", "shelf ".repeat(30).trim_end())),
        "\"first shelf shelf shelf shel\" … \"shelf shelf shelf shelf last\" (190 characters, in full above)"
    );
    for text in ["本棚".repeat(80), "\u{200b}".repeat(300)] {
        assert!(width(&brief(&text)) <= 110, "{}", brief(&text));
    }
}

#[test]
fn a_line_breaks_between_words_before_the_last_column_and_at_80_on_a_wide_screen() {
    let line =
        "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen";
    for (columns, most) in [(20, 19), (80, 79), (300, 79)] {
        let screen = Screen::of(Some((columns, 24)));

        let text = wrapped(screen, line, "  ");

        assert!(text.lines().all(|line| width(line) <= most), "{text}");
        assert!(text.lines().all(|line| line.starts_with("  ")), "{text}");
        let words: Vec<&str> = text.split_whitespace().collect();
        assert_eq!(words.join(" "), line);
        assert!(text.contains('\n'), "{text}");
    }
    let screen = Screen::of(Some((20, 24)));
    let long = "a".repeat(50);
    assert_eq!(wrapped(screen, &long, "  "), format!("  {long}"));
    assert!(on_one_row(screen, &"a".repeat(19)) && !on_one_row(screen, &"a".repeat(20)));
}

#[test]
fn a_question_fits_when_its_last_row_is_the_last_of_the_screen() {
    let screen = Screen::of(Some((80, 24)));
    let lines = |count: usize| vec!["line"; count].join("\n");

    assert!(fits(screen, &lines(24)));
    assert!(!fits(screen, &lines(25)));
    // A line longer than the screen is wide takes two rows.
    assert!(!fits(
        screen,
        &format!("{}\n{}", "a".repeat(100), lines(23))
    ));
}
