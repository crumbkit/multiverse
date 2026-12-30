//! The last lines of logs longer than one block of the search for them, and
//! logs that change while their last lines are passed.

use std::cell::Cell;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::ops::ControlFlow;
use std::path::Path;

use super::{Kept, read, request, running, server_log, write_log, write_record};
use crate::engine::host::MOST_FOLLOW_BYTES;
use crate::logs::{LineSink, LogLine, LogNote, LogRequest, logs};
use crate::record::store::RunStore;
use crate::record::testing::{FakeProcesses, host_at, workspace, write_file};

/// The bytes of one block of the search.
const BLOCK: usize = 64 * 1024;

fn last(lines: usize, follow: bool) -> LogRequest {
    let mut request = request(follow);
    request.lines = Some(lines);
    request
}

/// Returns the last `lines` lines of a log that holds `text`.
fn last_of(text: &str, lines: usize) -> Vec<String> {
    let state = tempfile::tempdir().unwrap();
    write_log(state.path(), text);
    let mut sink = Kept::new(usize::MAX);
    read(
        state.path(),
        &last(lines, false),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();
    assert!(sink.notes.is_empty());
    sink.lines.into_iter().map(|(_, text)| text).collect()
}

/// Checks `last_of` against the lines of the whole `text`.
#[track_caller]
fn check(text: &str, lines: usize) {
    let all: Vec<&str> = text.lines().collect();
    let expected = &all[all.len().saturating_sub(lines)..];
    let found = last_of(text, lines);
    assert!(
        found == expected,
        "{} of {} lines for {lines}",
        found.len(),
        expected.len()
    );
}

/// Returns `count` numbered lines.
fn numbered(count: usize) -> String {
    (0..count).map(|line| format!("line {line}\n")).collect()
}

#[test]
fn every_line_asked_for_comes_from_a_log_of_many_blocks() {
    let text = numbered(200_000);
    assert!(text.len() > 2 * usize::try_from(MOST_FOLLOW_BYTES).unwrap());
    for lines in [0, 1, 50, 6_000, 150_000, 200_000, 200_001, usize::MAX] {
        check(&text, lines);
        check(&format!("{text}unfinished"), lines);
    }
}

#[test]
fn blank_lines_and_a_log_with_no_line_feed_are_counted() {
    for text in ["", "\n", "\n\n\n", "a\n\n", "alone", "a\r\nb\r\n"] {
        for lines in [0, 1, 2, 9] {
            check(text, lines);
        }
    }
    check(&"\n".repeat(BLOCK * 2 + 1), BLOCK + 1);
}

#[test]
fn a_line_start_at_or_beside_a_block_edge_is_found() {
    for length in BLOCK - 3..=BLOCK + 3 {
        for end in ["", "\n"] {
            let text = format!("first\nsecond\n{}{end}", "x".repeat(length));
            for lines in 1..=4 {
                check(&text, lines);
            }
        }
    }
}

#[test]
fn a_line_longer_than_one_block_comes_whole() {
    let text = format!("first\n{}\nlast\n", "x".repeat(BLOCK * 3));
    for lines in 1..=4 {
        check(&text, lines);
    }
}

#[test]
fn a_character_across_a_block_edge_comes_whole() {
    for pad in 0..4 {
        let text = format!(
            "first\n{}{}\nlast\n",
            "\u{1f980}".repeat(BLOCK / 2),
            "x".repeat(pad)
        );
        check(&text, 2);
    }
}

#[test]
fn a_line_longer_than_one_read_comes_in_parts_that_count_as_one_line() {
    let most = usize::try_from(MOST_FOLLOW_BYTES).unwrap();
    let found = last_of(&format!("first\n{}\nlast\n", "x".repeat(most + 10)), 2);
    let lengths: Vec<usize> = found.iter().map(String::len).collect();
    assert_eq!(lengths, [most, 10, 4]);
}

#[test]
fn a_follow_from_no_last_lines_passes_an_unfinished_line_longer_than_a_block_whole() {
    let state = tempfile::tempdir().unwrap();
    let long = "x".repeat(BLOCK * 2);
    write_log(state.path(), &format!("first\n{long}"));
    write_record(state.path(), &running(host_at(4242, 2)));
    let mut sink = Kept::new(usize::MAX);

    read(
        state.path(),
        &last(0, true),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();

    assert!(sink.texts() == [long.as_str()]);
}

#[test]
fn a_cancelled_read_passes_no_lines() {
    let state = tempfile::tempdir().unwrap();
    write_log(state.path(), &numbered(20_000));
    for follow in [false, true] {
        let cancel = crate::cancel::Cancel::new();
        cancel.cancel();
        let mut cancelled = last(10_000, follow);
        cancelled.cancel = Some(cancel);
        let mut sink = Kept::new(usize::MAX);

        read(
            state.path(),
            &cancelled,
            &mut sink,
            &FakeProcesses::default(),
        )
        .unwrap();

        assert!(sink.lines.is_empty() && sink.notes.is_empty());
    }
}

/// A sink that changes the log once, when it receives the first line.
struct Changing<'a> {
    /// What it received.
    kept: Kept,
    /// The change, until it is made.
    change: Option<&'a dyn Fn()>,
}

impl LineSink for Changing<'_> {
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()> {
        if let Some(change) = self.change.take() {
            change();
        }
        self.kept.line(line)
    }

    fn note(&mut self, note: LogNote) {
        self.kept.note(note);
    }
}

/// Returns what a read of the last `lines` lines passes while `change` runs
/// at its first line. The process has ended, so a follow ends too.
fn changed(state: &Path, lines: usize, follow: bool, change: &dyn Fn()) -> Kept {
    write_record(state, &running(host_at(4242, 2)));
    let mut sink = Changing {
        kept: Kept::new(usize::MAX),
        change: Some(change),
    };
    logs(
        &RunStore::new(state),
        state,
        &crate::engine::container::LabelPrefix::mxv(),
        &workspace(),
        &last(lines, follow),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();
    sink.kept
}

fn append(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the log that is being read"
    )]
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

#[test]
fn a_line_written_during_the_first_lines_is_followed_once() {
    let text = numbered(200_000);
    for follow in [false, true] {
        let state = tempfile::tempdir().unwrap();
        write_log(state.path(), &format!("{text}unfin"));
        let log = server_log(state.path());

        let kept = changed(state.path(), 150_000, follow, &|| {
            append(&log, "ished\nlate\n");
        });

        let mut expected: Vec<&str> = text.lines().skip(50_001).collect();
        if follow {
            expected.extend(["unfinished", "late"]);
        } else {
            expected.push("unfin");
        }
        assert!(kept.texts() == expected, "follow {follow}");
        assert!(kept.notes.is_empty());
    }
}

#[test]
fn a_log_emptied_during_the_first_lines_gives_a_note_and_a_follow_goes_on_from_its_start() {
    // The new contents end after the first read's end, so only the length
    // that the log had tells that it was emptied.
    let text = numbered(200_000);
    let fresh: String = (0..160_000).map(|line| format!("new {line}\n")).collect();
    assert!(fresh.len() > usize::try_from(MOST_FOLLOW_BYTES).unwrap());
    for follow in [false, true] {
        let state = tempfile::tempdir().unwrap();
        write_log(state.path(), &text);
        let log = server_log(state.path());

        let kept = changed(state.path(), usize::MAX, follow, &|| {
            write_file(&log, &fresh);
        });

        let found = kept.texts();
        let old = found
            .iter()
            .take_while(|line| line.starts_with("line"))
            .count();
        assert!(old > 0 && old < 200_000);
        assert!(found[..old].iter().copied().eq(text.lines().take(old)));
        let expected: Vec<&str> = if follow {
            fresh.lines().collect()
        } else {
            Vec::new()
        };
        assert!(found[old..] == expected, "follow {follow}");
        assert_eq!(kept.notes, [LogNote::Emptied]);
    }
}

#[test]
fn a_log_replaced_during_the_first_lines_is_read_to_its_end_before_a_follow_moves_on() {
    let text = numbered(200_000);
    for follow in [false, true] {
        let state = tempfile::tempdir().unwrap();
        write_log(state.path(), &text);
        let log = server_log(state.path());

        let kept = changed(state.path(), 150_000, follow, &|| {
            #[expect(
                clippy::disallowed_methods,
                reason = "the test renames the log that is being read, as a rotation does"
            )]
            std::fs::rename(&log, log.with_extension("old")).unwrap();
            write_file(&log, "new\n");
        });

        let mut expected: Vec<&str> = text.lines().skip(50_000).collect();
        if follow {
            expected.push("new");
        }
        assert!(kept.texts() == expected, "follow {follow}");
        assert!(kept.notes.is_empty());
    }
}

/// A sink with room for `room` bytes of lines.
struct Small {
    /// What it received.
    kept: Kept,
    /// The most that the lines may cost.
    room: usize,
}

impl LineSink for Small {
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()> {
        self.kept.line(line)
    }

    fn room(&self) -> Option<usize> {
        Some(self.room)
    }

    fn note(&mut self, note: LogNote) {
        assert!(self.kept.lines.is_empty(), "the note comes first");
        self.kept.note(note);
    }
}

/// Returns what a sink with `room` receives of a log that holds `text`. The
/// process has ended, so a follow ends too.
fn small(text: &str, lines: usize, follow: bool, room: usize) -> Kept {
    let state = tempfile::tempdir().unwrap();
    write_log(state.path(), text);
    write_record(state.path(), &running(host_at(4242, 2)));
    let mut sink = Small {
        kept: Kept::new(usize::MAX),
        room,
    };
    logs(
        &RunStore::new(state.path()),
        state.path(),
        &crate::engine::container::LabelPrefix::mxv(),
        &workspace(),
        &last(lines, follow),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();
    sink.kept
}

#[test]
fn lines_that_cost_more_than_the_room_are_passed_from_the_newest_after_a_note() {
    for (text, lines, room, expected) in [
        ("one\ntwo\nthree\n", 9, 14, &["one", "two", "three"][..]),
        ("one\ntwo\nthree\n", 9, 13, &["two", "three"]),
        ("one\ntwo\nthree\n", 2, 10, &["two", "three"]),
        ("one\ntwo\nthree\n", 9, 9, &["three"]),
        ("one\ntwo\nthree\n", 9, 0, &["three"]),
        ("one\ntwo\nab", 9, 7, &["two", "ab"]),
        ("one\ntwo\nab", 9, 6, &["ab"]),
        ("", 9, 0, &[]),
    ] {
        for follow in [false, true] {
            let kept = small(text, lines, follow, room);
            assert_eq!(kept.texts(), expected, "{text:?} {lines} {room} {follow}");
            let all = text.lines().count().min(lines);
            let shortened = expected.len() < all;
            assert_eq!(kept.notes.len(), usize::from(shortened));
            assert!(kept.notes.iter().all(|note| *note == LogNote::Shortened));
        }
    }
}

#[test]
fn a_log_much_longer_than_the_room_passes_exactly_the_newest_lines_that_fit() {
    let text = numbered(600_000);
    let all: Vec<&str> = text.lines().collect();
    for room in [100, 100_000, usize::try_from(MOST_FOLLOW_BYTES).unwrap()] {
        let mut cost = 0;
        let fit = all
            .iter()
            .rev()
            .take_while(|line| {
                cost += line.len() + 1;
                cost <= room
            })
            .count();
        for (lines, shortened) in [(5, false), (usize::MAX, true)] {
            let kept = small(&text, lines, false, room);
            let expected = &all[all.len() - fit.min(lines)..];
            assert!(kept.texts() == expected, "{lines} {room}");
            assert_eq!(kept.notes.is_empty(), !shortened);
        }
    }
}

#[test]
fn the_room_never_passes_the_end_of_a_line_that_the_search_did_not_reach_the_start_of() {
    // Lines that end in `\r\n` cost the least for their bytes.
    let blank = "\r\n".repeat(3 * 1024 * 1024);
    let kept = small(&blank, usize::MAX, false, 2 * 1024 * 1024);
    assert_eq!(kept.lines.len(), 2 * 1024 * 1024);
    assert_eq!(kept.notes, [LogNote::Shortened]);

    let long = format!("{}\nlast\n", "x".repeat(4 * 1024 * 1024));
    let kept = small(&long, 2, false, 10);
    assert_eq!(kept.texts(), ["last"]);
}

/// A sink that changes the log after it counted the cost of `counted` lines,
/// which is before it receives the first one. Each line costs 40 more than
/// its bytes, and 100 more for each `z`.
struct Rewriting<'a> {
    /// What it received.
    kept: Kept,
    /// The most that the lines may cost.
    room: usize,
    /// How many lines it still counts before the change.
    counted: Cell<usize>,
    /// The change.
    change: &'a dyn Fn(),
}

impl LineSink for Rewriting<'_> {
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()> {
        self.kept.line(line)
    }

    fn room(&self) -> Option<usize> {
        Some(self.room)
    }

    fn cost(&self, line: &LogLine<'_>) -> usize {
        let counted = self.counted.get();
        if counted == 1 {
            (self.change)();
        }
        self.counted.set(counted.saturating_sub(1));
        line.text.len() + 40 + 100 * line.text.matches('z').count()
    }

    fn note(&mut self, note: LogNote) {
        self.kept.note(note);
    }
}

/// Returns what a sink with `room` receives of the last `lines` lines of a
/// log that holds `first`, which counts as `counted` lines, when `change`
/// changes the log between the two reads.
fn rewritten(
    first: &str,
    (lines, counted, room): (usize, usize, usize),
    follow: bool,
    change: &dyn Fn(&Path),
) -> Kept {
    let state = tempfile::tempdir().unwrap();
    write_log(state.path(), first);
    write_record(state.path(), &running(host_at(4242, 2)));
    let log = server_log(state.path());
    let mut sink = Rewriting {
        kept: Kept::new(usize::MAX),
        room,
        counted: Cell::new(counted),
        change: &|| change(&log),
    };
    logs(
        &RunStore::new(state.path()),
        state.path(),
        &crate::engine::container::LabelPrefix::mxv(),
        &workspace(),
        &last(lines, follow),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();
    sink.kept
}

#[test]
fn a_log_emptied_and_grown_again_between_the_two_reads_keeps_within_the_room() {
    use LogNote::{Emptied, Shortened};
    const LARGE: usize = 1024 * 1024;
    let long = "x".repeat(4_000);
    let finished = format!("{long}\n{long}\n");
    let unfinished = format!("{long}\n{long}");
    let short = "y\n".repeat(4_002);
    // Each `z` costs 101, so one of these lines alone is over a small room.
    let costly = format!("{0}\n{0}\n", "z".repeat(4_000));
    for (first, fresh, room, notes, passed) in [
        (&finished, &short, LARGE, &[Emptied][..], 2),
        (&finished, &short, 10_000, &[Emptied], 2),
        (&finished, &short, 5_000, &[Shortened, Emptied], 1),
        (&unfinished, &short, LARGE, &[Emptied], 2),
        (&finished, &costly, LARGE, &[Emptied], 2),
        (&finished, &costly, 10_000, &[Emptied], 1),
    ] {
        for follow in [false, true] {
            let kept = rewritten(first, (2, 2, room), follow, &|log| write_file(log, fresh));

            assert_eq!(kept.notes, notes, "{room} {follow}");
            // A follow passes what the new log holds after the old end.
            let later = if follow {
                (fresh.len() - first.len()).div_ceil(2)
            } else {
                0
            };
            assert_eq!(kept.lines.len(), passed + later, "{room} {follow}");
        }
    }
}

#[test]
fn a_log_that_stays_or_only_grows_between_the_two_reads_gives_no_warning() {
    for (first, all) in [
        ("one\ntwo\nthree\n", ["two", "three", "late"].as_slice()),
        ("one\ntwo\nthr", &["two", "three", "late"]),
    ] {
        let grown = if first.ends_with('\n') {
            "late\n"
        } else {
            "ee\nlate\n"
        };
        for follow in [false, true] {
            for grows in [false, true] {
                let kept = rewritten(first, (2, 2, 1_000), follow, &|log| {
                    if grows {
                        append(log, grown);
                    }
                });

                let old: Vec<&str> = first.lines().skip(1).collect();
                let expected = if follow && grows { all } else { &old };
                assert_eq!(kept.texts(), expected, "{first:?} {follow} {grows}");
                assert!(kept.notes.is_empty(), "{first:?} {follow} {grows}");
            }
        }
    }
}

#[test]
fn a_line_that_costs_more_than_was_counted_never_makes_the_count_negative() {
    let state = tempfile::tempdir().unwrap();
    write_log(state.path(), "a\nb\nc\n");
    let log = server_log(state.path());
    let long = "z".repeat(5);
    let mut sink = Rewriting {
        kept: Kept::new(usize::MAX),
        room: 100,
        counted: Cell::new(3),
        change: &|| write_file(&log, &format!("{long}\n")),
    };

    logs(
        &RunStore::new(state.path()),
        state.path(),
        &crate::engine::container::LabelPrefix::mxv(),
        &workspace(),
        &last(9, false),
        &mut sink,
        &FakeProcesses::default(),
    )
    .unwrap();

    assert!(sink.kept.lines.is_empty());
    assert_eq!(sink.kept.notes, [LogNote::Shortened, LogNote::Emptied]);
}
