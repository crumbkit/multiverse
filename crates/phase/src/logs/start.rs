//! Reading what a host process wrote in a start that failed, for a host program
//! that shows the end of it.

use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::Path;

use super::{MOST_TAIL_BYTES, log_name};
use crate::name::WorkspaceId;
use crate::record::store;
use crate::report::{AppOutcome, AppReport};

/// Returns the end of what the process that `failed` names wrote to its log in
/// the start that failed, as
/// [`Phase::log_of_failed_start`](crate::Phase::log_of_failed_start) describes.
pub(crate) fn log_of_failed_start(
    state_dir: &Path,
    workspace: &WorkspaceId,
    failed: &AppReport,
) -> Option<String> {
    let AppOutcome::Failed { process, .. } = &failed.outcome else {
        return None;
    };
    let log = log_name(workspace, &failed.app, process);
    let written = written_since(state_dir, &log, failed.log_start?).ok()?;
    Some(String::from_utf8_lossy(&written).into_owned())
}

/// Returns the bytes of the log `log`, relative to `state_dir`, from the offset
/// `start` to its end, or only the whole lines of its last
/// [`MOST_TAIL_BYTES`] bytes when it holds more. A log that is shorter than
/// `start` gives none, because it no longer holds where the process started.
fn written_since(state_dir: &Path, log: &Path, start: u64) -> io::Result<Vec<u8>> {
    let mut file = store::open_unlinked(state_dir, log)?;
    let end = file.metadata()?.len();
    let from = start.max(end.saturating_sub(MOST_TAIL_BYTES));
    // The read takes the byte before a cut too, so that it can tell whether
    // the cut begins a line.
    let before = if from > start { from - 1 } else { from };
    file.seek(SeekFrom::Start(before))?;
    let mut bytes = Vec::new();
    file.take(end.saturating_sub(before))
        .read_to_end(&mut bytes)?;
    if from > start {
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        bytes.drain(..newline.map_or(bytes.len(), |newline| newline + 1));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
