//! Passes the last lines of a host process's log to a sink, before a follow
//! passes the later ones.

use std::io;

use super::{LineSink, LogLine, LogNote};
use crate::engine::host::{LogFollower, MOST_FOLLOW_BYTES};

/// How [`pass_last`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// It passed every complete line up to the follower's first position,
    /// and the follower holds the unfinished line after them.
    Passed,
    /// The log was emptied before then, which the sink heard, so some lines
    /// are missing.
    Emptied,
    /// The sink broke, or the read was cancelled.
    Stopped,
}

/// Some lines, counted against a sink's room.
struct Fit {
    /// What they cost.
    cost: usize,
    /// How many of them there are.
    count: usize,
}

/// Passes the last `lines` lines before `follower`'s position to `sink`, and
/// leaves the follower at that position. An unfinished last line counts as
/// one of them and stays in the follower. When the lines cost more than the
/// sink has room for, only the newest that fit are passed, and at least the
/// last one, after [`LogNote::Shortened`]. The lines are read once to count
/// their cost and once to pass them. When a log that was emptied and has
/// grown again between the two holds other lines, no more of them are passed
/// than were counted and fit, and [`LogNote::Emptied`] tells that some are
/// missing. It holds one read of the log at a time, whatever the number of
/// lines.
///
/// # Errors
///
/// Returns the error that kept the log from being read.
pub(super) fn pass_last(
    follower: &mut LogFollower,
    lines: usize,
    sink: &mut dyn LineSink,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Ended> {
    let end = follower.position()?;
    let room = sink.room();
    // A line costs at least half its bytes, because one that ends in `\r\n`
    // loses one of the two. So the first piece of a longer stretch never
    // fits, and may be the end of a line. The stretch is also longer than
    // two reads, so that piece is never the only one.
    let most = room.map(|room| {
        let room = u64::try_from(room).unwrap_or(u64::MAX);
        room.max(MOST_FOLLOW_BYTES)
            .saturating_mul(2)
            .saturating_add(1)
    });
    let Some(start) = follower.back_to_last(lines, most, cancelled)? else {
        return Ok(emptied(sink));
    };
    let mut left = Fit { cost: 0, count: 0 };
    if room.is_some() {
        while follower.position()? < end {
            if cancelled() {
                return Ok(Ended::Stopped);
            }
            let Some(read) = follower.lines_before(end)? else {
                return Ok(emptied(sink));
            };
            for line in &read {
                left.add(sink, line);
            }
        }
        if let Some(rest) = follower.take_partial() {
            left.add(sink, &rest);
        }
        follower.seek(start)?;
    }
    // Without a room, nothing was counted.
    let counted = room.is_some();
    let room = room.unwrap_or(usize::MAX);
    if left.over(room) {
        sink.note(LogNote::Shortened);
    }
    let mut passed = Fit { cost: 0, count: 0 };
    let mut full = false;
    while follower.position()? < end {
        if cancelled() {
            return Ok(Ended::Stopped);
        }
        let Some(read) = follower.lines_before(end)? else {
            return Ok(emptied(sink));
        };
        for line in &read {
            if full {
                break;
            }
            if left.over(room) {
                left.cost = left.cost.saturating_sub(sink.cost(&LogLine::merged(line)));
                left.count -= 1;
                continue;
            }
            passed.add(sink, line);
            full = passed.over(room) || (counted && passed.count > left.count);
            if !full && sink.line(&LogLine::merged(line)).is_break() {
                return Ok(Ended::Stopped);
            }
        }
    }
    if !full && let Some(rest) = follower.partial() {
        passed.add(sink, &rest);
    }
    // The log only grows after `end`, so the lines differ from those that
    // were counted only when it was emptied and has grown again.
    let changed = passed.count != left.count || passed.cost != left.cost;
    Ok(if counted && changed {
        emptied(sink)
    } else {
        Ended::Passed
    })
}

impl Fit {
    /// Adds the line `text`.
    fn add(&mut self, sink: &dyn LineSink, text: &str) {
        self.cost = self.cost.saturating_add(sink.cost(&LogLine::merged(text)));
        self.count += 1;
    }

    /// Reports whether the lines cost more than `room`, which one line alone
    /// may do.
    const fn over(&self, room: usize) -> bool {
        self.cost > room && self.count > 1
    }
}

/// Tells `sink` that the log was emptied.
fn emptied(sink: &mut dyn LineSink) -> Ended {
    sink.note(LogNote::Emptied);
    Ended::Emptied
}
