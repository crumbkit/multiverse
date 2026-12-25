//! Reads the log of a container for the runner: for a log probe, the lines
//! after those that the last read handed over, and for a reader of an app's
//! log, the log of the recorded container once its labels are checked. The
//! `docker logs` of the second is in `objects::logs`.

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

use crate::calendar::{civil_from_days, days_from_civil};
use crate::clock::now;
use crate::engine::container::command::{MOST_OUTPUT_BYTES, message, quick};
use crate::engine::container::names::{self, Identity, LabelPrefix, Scope};
use crate::engine::container::objects::{self, inspect_id};
use crate::engine::container::runner::docker_error;
use crate::engine::probe::LogLines;
use crate::error::PhaseError;
use crate::name::WorkspaceId;
use crate::record::ContainerId;
use crate::record::store::RunStore;

/// The shortest time between two reads of a waiting container's output for
/// a log probe.
pub(crate) const LOG_INTERVAL: Duration = Duration::from_millis(100);

/// Passes the log of the container `id` that the run record of
/// `workspace` names for the process that `request` names to `line`, as
/// [`objects::logs`] does with the request's lines and follow, after it
/// inspects the container with the app's scope. It returns the note that
/// says why no lines passed, or `None` when it read the log. A process
/// name that is not a service name, or an `id` that is not a container
/// id, gives [`crate::LogNote::EntryUnusable`], and a container that docker no
/// longer has gives [`crate::LogNote::ContainerGone`]. One whose labels do not
/// name the app's scope fails with the foreign cause, so docker's own
/// errors never reach `line` as lines of the app.
///
/// # Errors
///
/// Returns [`PhaseError::Docker`] when the inspection or `docker logs`
/// fails.
pub(crate) fn recorded_logs(
    state_dir: &std::path::Path,
    labels: &LabelPrefix,
    workspace: &WorkspaceId,
    id: &ContainerId,
    request: &crate::logs::LogRequest,
    line: &mut dyn FnMut(bool, &str) -> std::ops::ControlFlow<()>,
) -> Result<Option<crate::LogNote>, PhaseError> {
    use crate::LogNote;
    let scope = Scope::app(
        Identity {
            id: workspace.clone(),
            run_record: RunStore::new(state_dir).path(workspace),
            labels: labels.clone(),
        },
        &request.app,
    );
    let (Ok(service), Ok(docker_id)) = (
        names::ServiceName::new(request.process.as_str()),
        names::ContainerId::new(id.as_str()),
    ) else {
        return Ok(Some(LogNote::EntryUnusable));
    };
    match inspect_id(&scope, &service, &docker_id) {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(Some(LogNote::ContainerGone)),
        Err(error) => return Err(docker_error(&error)),
    }
    objects::logs(id, request, line).map_err(|error| docker_error(&error))?;
    Ok(None)
}

/// The text that ends a line longer than a docker command keeps, which
/// phase hands over cut short.
pub(super) const CUT_LINE: &str = " [cut by phase]";

/// Returns the lines that `docker logs --timestamps` printed on `stdout`
/// and `stderr`, each as its timestamp and its text, in the order of their
/// timestamps. Docker prints each timestamp in a fixed width, so text
/// order is time order.
///
/// A stream that filled the `cap` bytes that a docker command keeps lost
/// its later lines, and its last kept line may be cut. That line is left
/// out, and so is every line of either stream stamped after the last whole
/// line of a full stream, so a later read that starts from the last line
/// handed over misses nothing. A full stream that holds no whole line
/// holds one line longer than `cap`, which is handed over cut short and
/// ended with [`CUT_LINE`], so the reads move past it.
fn stamped<'a>(stdout: &'a str, stderr: &'a str, cap: u64) -> Vec<(&'a str, String)> {
    let split = |line: &'a str| line.split_once(' ').unwrap_or((line, ""));
    let mut lines: Vec<(&str, String)> = Vec::new();
    let mut until: Option<&str> = None;
    for stream in [stdout, stderr] {
        let mut kept: Vec<&str> = stream.lines().collect();
        if u64::try_from(stream.len()).unwrap_or(u64::MAX) >= cap {
            let cut = kept.pop();
            let last = match (kept.last(), cut) {
                (Some(last), _) => split(last).0,
                (None, Some(cut)) => {
                    let (stamp, text) = split(cut);
                    lines.push((stamp, format!("{text}{CUT_LINE}")));
                    stamp
                }
                (None, None) => continue,
            };
            until = Some(until.map_or(last, |until| until.min(last)));
        }
        lines.extend(kept.into_iter().map(|line| {
            let (stamp, text) = split(line);
            (stamp, text.to_owned())
        }));
    }
    if let Some(until) = until {
        lines.retain(|(stamp, _)| *stamp <= until);
    }
    lines.sort_by(|left, right| left.0.cmp(right.0));
    lines
}

/// Returns the timestamp one nanosecond after `stamp`, which docker
/// printed as `2026-11-05T10:00:00.123456789Z`, with nine digits of
/// fraction. The nanosecond carries into the seconds and on into the date.
/// A stamp that is not in that form comes back as it is.
pub(super) fn just_after(stamp: &str) -> String {
    Stamp::parse(stamp).map_or_else(|| stamp.to_owned(), |parsed| parsed.next().to_string())
}

/// A UTC time as docker prints it in `docker logs --timestamps`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    /// Days since 1970-01-01.
    days: i64,
    /// Seconds since midnight.
    seconds: u32,
    /// Nanoseconds since the second.
    nanos: u32,
}

impl Stamp {
    /// Seconds in a day.
    const DAY: u32 = 86_400;
    /// Nanoseconds in a second.
    const SECOND: u32 = 1_000_000_000;

    /// Reads `YYYY-MM-DDTHH:MM:SS.fZ`, where the fraction has one to nine
    /// digits.
    fn parse(stamp: &str) -> Option<Self> {
        let (date, rest) = stamp.split_once('T')?;
        let (time, fraction) = rest.strip_suffix('Z')?.split_once('.')?;
        let mut date = date.splitn(3, '-');
        let year: i64 = number(date.next()?)?;
        let month: u32 = number(date.next()?)?;
        let day: u32 = number(date.next()?)?;
        let mut time = time.splitn(3, ':');
        let hours: u32 = number(time.next()?)?;
        let minutes: u32 = number(time.next()?)?;
        let seconds: u32 = number(time.next()?)?;
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hours > 23
            || minutes > 59
            || seconds > 59
            || fraction.is_empty()
            || fraction.len() > 9
        {
            return None;
        }
        let nanos: u32 = number(&format!("{fraction:0<9}"))?;
        Some(Self {
            days: days_from_civil(year, month, day),
            seconds: hours * 3600 + minutes * 60 + seconds,
            nanos,
        })
    }

    /// Returns the time one nanosecond later.
    const fn next(self) -> Self {
        let mut next = self;
        next.nanos += 1;
        if next.nanos == Self::SECOND {
            next.nanos = 0;
            next.seconds += 1;
            if next.seconds == Self::DAY {
                next.seconds = 0;
                next.days += 1;
            }
        }
        next
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (year, month, day) = civil_from_days(self.days);
        write!(
            formatter,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:09}Z",
            self.seconds / 3600,
            self.seconds / 60 % 60,
            self.seconds % 60,
            self.nanos,
        )
    }
}

/// Reads `text`, which holds only ASCII digits, as a number.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The output of a container, read with `docker logs --timestamps` at most
/// once each [`LOG_INTERVAL`], for a log probe. Each read asks only for
/// the lines since the last line that it handed over, so a container that
/// writes more than a docker command keeps still shows its later lines,
/// and a line that a read cut short comes back whole in the next read.
pub(super) struct DockerLogs {
    /// The container.
    id: names::ContainerId,
    /// The timestamp of the last line handed over, and how many lines with
    /// that timestamp were handed over, or `None` before the first line.
    pub(super) since: Option<(String, usize)>,
    /// When the output was last read.
    last: Option<Instant>,
    /// The bytes of each stream that a read keeps.
    pub(super) cap: u64,
}

impl DockerLogs {
    /// Returns the reader of the output of the container `id`.
    pub(super) const fn new(id: names::ContainerId) -> Self {
        Self {
            id,
            since: None,
            last: None,
            cap: MOST_OUTPUT_BYTES,
        }
    }

    /// Returns the lines of `stdout` and `stderr`, which `docker logs
    /// --timestamps` printed, that come after the lines already handed
    /// over, and counts them as handed over.
    pub(super) fn after(&mut self, stdout: &str, stderr: &str) -> Vec<String> {
        let (since, already) = self.since.clone().unwrap_or_default();
        let mut repeated = already;
        let mut handed = Vec::new();
        // The latest stamp handed over, how many lines carry it, and
        // whether a read cut one of them short.
        let mut latest: Option<(&str, usize, bool)> = None;
        for (stamp, text) in stamped(stdout, stderr, self.cap) {
            if !since.is_empty() && stamp < since.as_str() {
                continue;
            }
            if stamp == since && repeated > 0 {
                repeated -= 1;
                continue;
            }
            let cut = text.ends_with(CUT_LINE);
            latest = match latest {
                Some((last, count, was_cut)) if last == stamp => {
                    Some((last, count + 1, was_cut || cut))
                }
                _ => Some((stamp, 1, cut)),
            };
            handed.push(text);
        }
        if let Some((stamp, count, cut)) = latest {
            self.since = Some(if cut {
                // `--since` includes its own time, so the next read starts
                // just after the cut line, which would fill it again.
                (just_after(stamp), 0)
            } else if stamp == since {
                (since.clone(), already + count)
            } else {
                (stamp.to_owned(), count)
            });
        }
        handed
    }
}

impl LogLines for DockerLogs {
    fn new_lines(&mut self) -> io::Result<Vec<String>> {
        let at = now();
        if self
            .last
            .is_some_and(|last| at.saturating_duration_since(last) < LOG_INTERVAL)
        {
            return Ok(Vec::new());
        }
        self.last = Some(at);
        let mut args = vec!["logs", "--timestamps"];
        if let Some((since, _)) = &self.since {
            args.extend(["--since", since.as_str()]);
        }
        args.extend(["--", self.id.as_str()]);
        let finished = quick(args, "logs").map_err(|error| io::Error::other(error.to_string()))?;
        if !finished.status.success() {
            return Err(io::Error::other(message(&finished.stderr)));
        }
        Ok(self.after(&finished.stdout, &finished.stderr))
    }
}
