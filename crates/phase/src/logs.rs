//! Reading a process's log. A host process's keeper gives the process a
//! log file at `<state dir>/logs/<workspace id>/<app>.<process>.log`,
//! which receives both its output streams.
//!
//! [`logs`] opens the log and the run record read-only and takes no lock.

use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cancel::Cancel;
use crate::clock::pause;
use crate::engine::host::LogFollower;
use crate::error::{Operation, PhaseError};
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::record::process::{self, Identity, Processes};
use crate::record::run::HostEntry;
use crate::record::store::{self, RunStore};

mod last;
mod line;
mod start;

pub(crate) use start::log_of_failed_start;

use last::{Ended, pass_last};
pub use line::{LineSink, LogLine, LogNote, LogRequest, LogStream};

/// How long [`logs`] waits before it reads a followed log again. A log
/// file gives no event when it grows, so a follower polls it.
pub(crate) const FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

/// The most bytes of a log that [`tail`] reads, from the log's end.
pub const MOST_TAIL_BYTES: u64 = 64 * 1024;

/// Returns the log file of `process` of `app` in the workspace whose
/// stable id is `workspace`, under the state directory `state_dir`.
pub(crate) fn log_path(
    state_dir: &Path,
    workspace: &WorkspaceId,
    app: &AppName,
    process: &ProcessName,
) -> PathBuf {
    state_dir.join(log_name(workspace, app, process))
}

/// Returns the path that [`log_path`] gives, relative to the state directory.
fn log_name(workspace: &WorkspaceId, app: &AppName, process: &ProcessName) -> PathBuf {
    Path::new("logs")
        .join(workspace.as_str())
        .join(format!("{app}.{process}.log"))
}

/// Returns the last `lines` lines of the file at `path`, read from its
/// last [`MOST_TAIL_BYTES`] bytes, or no lines when it cannot be read. An
/// unfinished last line counts as a line, and one longer than those bytes
/// is left out. A request for more lines than those bytes hold returns
/// fewer. [`crate::Phase::logs`] passes every line asked for.
#[must_use]
pub fn tail(path: &Path, lines: usize) -> Vec<String> {
    let bytes = last_bytes(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    let skip = all.len().saturating_sub(lines);
    all.into_iter().skip(skip).map(str::to_owned).collect()
}

/// Returns the last [`MOST_TAIL_BYTES`] bytes of the file at `path`,
/// without the piece of a line that they start inside.
fn last_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = store::open(path)?;
    let end = file.metadata()?.len();
    let start = end.saturating_sub(MOST_TAIL_BYTES);
    // The read takes the byte before `start` too, so that it can tell
    // whether `start` begins a line.
    let before = start.saturating_sub(1);
    file.seek(SeekFrom::Start(before))?;
    let mut bytes = Vec::new();
    file.take(end - before).read_to_end(&mut bytes)?;
    if start > 0 {
        // A read that starts inside a line drops that partial line, and
        // one that starts just after a newline drops only the newline.
        let cut = bytes.iter().position(|&byte| byte == b'\n');
        bytes.drain(..cut.map_or(bytes.len(), |newline| newline + 1));
    }
    Ok(bytes)
}

/// Passes the lines of the log that `request` names to `sink`, from the
/// log's start, or only its last `request.lines` lines. The lines are read
/// one part of the log at a time, so only the sink's [`LineSink::room`]
/// limits them. A log that is emptied before they are all read gives
/// [`LogNote::Emptied`]. With `request.follow`, it then passes each new
/// line until the sink breaks, or until the log is quiet and neither the
/// process nor its keeper runs, so nothing can write to it any more.
///
/// # Errors
///
/// Returns [`PhaseError::UnknownTarget`] when neither the record nor a log
/// file names the process, [`PhaseError::NotBuilt`] for `request.since`,
/// because a log file holds no times, [`PhaseError::LogUnreadable`] when
/// the log cannot be read, and the errors of reading the record and the
/// process table.
pub(crate) fn logs(
    store: &RunStore,
    state_dir: &Path,
    workspace: &WorkspaceId,
    request: &LogRequest,
    sink: &mut dyn LineSink,
    processes: &dyn Processes,
) -> Result<(), PhaseError> {
    if request.since.is_some() {
        return Err(PhaseError::NotBuilt {
            operation: Operation::Logs,
        });
    }
    let record = store.read(workspace)?;
    let (app, process) = (&request.app, &request.process);
    let host = record.as_ref().is_some_and(|record| {
        let (keeper, entry) = record.host_pair(app, process);
        keeper.is_some() || entry.is_some()
    });
    let path = log_path(state_dir, workspace, app, process);
    let unreadable = |source: io::Error| PhaseError::LogUnreadable {
        path: path.clone(),
        source,
    };
    let opened = match request.lines {
        // The follower opens at the log's end and then moves back to the
        // last lines, so that point bounds a read that does not follow.
        Some(_) => LogFollower::at_end(&path)
            .and_then(|follower| follower.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))),
        None => LogFollower::from_start(&path),
    };
    let mut follower = match opened {
        Ok(follower) => follower,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if !host {
                return Err(PhaseError::UnknownTarget {
                    target: format!("{app}/{process}"),
                });
            }
            LogFollower::at_end_or_empty(&path).map_err(unreadable)?
        }
        Err(error) => return Err(unreadable(error)),
    };
    let cancelled = || request.cancel.as_ref().is_some_and(Cancel::is_cancelled);
    if let Some(lines) = request.lines {
        if lines == 0 && !request.follow {
            return Ok(());
        }
        let ended = pass_last(&mut follower, lines, sink, &cancelled).map_err(unreadable)?;
        if ended == Ended::Stopped {
            return Ok(());
        }
        // The follower holds the unfinished last line, so a follow passes
        // it once it is finished.
        if !request.follow {
            if ended == Ended::Passed
                && let Some(rest) = follower.take_partial()
            {
                let _ = sink.line(&LogLine::merged(&rest));
            }
            return Ok(());
        }
    }
    let mut ended = false;
    loop {
        if cancelled() {
            return Ok(());
        }
        let lines = follower.lines().map_err(unreadable)?;
        let quiet = lines.is_empty();
        for line in &lines {
            if sink.line(&LogLine::merged(line)).is_break() {
                return Ok(());
            }
        }
        if quiet {
            if !request.follow {
                return Ok(());
            }
            if ended {
                // Nothing can finish the last line any more.
                if let Some(rest) = follower.take_partial() {
                    let _ = sink.line(&LogLine::merged(&rest));
                }
                return Ok(());
            }
            // The process can write its last lines after the read above and
            // end before this look at it, so one more read follows its end.
            if writing(store, workspace, app, process, processes)? {
                pause(FOLLOW_INTERVAL);
            } else {
                ended = true;
            }
        }
    }
}

/// Reports whether the keeper or the process of `process` of `app` that
/// the record names now still runs as the process phase started.
fn writing(
    store: &RunStore,
    workspace: &WorkspaceId,
    app: &AppName,
    process: &ProcessName,
    processes: &dyn Processes,
) -> Result<bool, PhaseError> {
    let Some(record) = store.read(workspace)? else {
        return Ok(false);
    };
    let (keeper, entry) = record.host_pair(app, process);
    let look = |named: Option<&HostEntry>| -> Result<Identity, PhaseError> {
        match named
            .filter(|named| named.live())
            .and_then(|named| named.host.as_ref())
        {
            Some(host) => process::identify(processes, host),
            None => Ok(Identity::Gone),
        }
    };
    let keeper = look(keeper)?;
    // Members that the process left in its group hold the log open and
    // may still write to it, so following goes on while they run. Reading
    // a log signals nothing, so no proof that the group is phase's own is
    // needed here.
    Ok(keeper == Identity::Ours || matches!(look(entry)?, Identity::Ours | Identity::LeaderGone))
}

#[cfg(test)]
mod tests;
