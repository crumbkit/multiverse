//! The search for where the last lines of a log start, which reads the log
//! backwards and holds one block of it.

use std::fs::File;
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt as _;

/// How many bytes of the log one read of the search takes.
const BLOCK_BYTES: u64 = 64 * 1024;

/// Returns the offset in `file` at which the last `lines` lines before
/// `within.end` start, or `within.start` when they start before it. An
/// unfinished last line counts as one of them, and when `lines` is 0 the
/// offset is that line's start. Once `cancelled` returns true, the search
/// stops and returns `within.end`.
///
/// # Errors
///
/// Returns [`io::ErrorKind::UnexpectedEof`] when `file` has become shorter
/// than `within.end`, and any other error of reading it.
pub(super) fn start_of_last(
    file: &File,
    lines: usize,
    within: Range<u64>,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<u64> {
    let Range { start: floor, end } = within;
    let Some(last) = end.checked_sub(1) else {
        return Ok(0);
    };
    let mut byte = [0_u8];
    file.read_exact_at(&mut byte, last)?;
    // The lines start after the line feed that ends the line before them.
    // The line feed at `end` ends the last of them, so it counts too.
    let mut wanted = if byte == *b"\n" {
        lines.saturating_add(1)
    } else {
        lines.max(1)
    };
    let mut block = Vec::new();
    let mut before = end;
    while before > floor {
        if cancelled() {
            return Ok(end);
        }
        let start = before.saturating_sub(BLOCK_BYTES).max(floor);
        block.resize(usize::try_from(before - start).unwrap_or_default(), 0);
        file.read_exact_at(&mut block, start)?;
        let found = block.iter().filter(|byte| **byte == b'\n').count();
        if found >= wanted {
            let feeds = (start..).zip(&block).filter(|(_, byte)| **byte == b'\n');
            // The wanted line feed counts from the block's end.
            return Ok(feeds
                .map(|(offset, _)| offset + 1)
                .nth(found - wanted)
                .unwrap_or(end));
        }
        wanted -= found;
        before = start;
    }
    Ok(floor)
}
