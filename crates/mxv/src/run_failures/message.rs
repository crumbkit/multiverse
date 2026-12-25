//! The sentence that each failure of a process verb prints.

use std::fmt;

use multiverse::{MANIFEST_FILE, in_quotes};

use super::RunFailure;
use super::grants::fmt_not_granted;
use super::ready::{fmt_not_ready, stopped_or_running};
use super::secrets::fmt_secret;
use crate::question::{listed, seen};

/// Writes the message of [`RunFailure::Unstoppable`] for the process group
/// `pid` of `process`. `not_started` names the units that an `up` which
/// found the group did not start, and is empty for `down`.
fn fmt_unstoppable(
    formatter: &mut fmt::Formatter<'_>,
    process: &str,
    pid: u32,
    unverified: bool,
    not_started: &[String],
) -> fmt::Result {
    let verb = if not_started.is_empty() {
        "`mxv down`"
    } else {
        "phase"
    };
    if unverified {
        write!(
            formatter,
            "the process that led the process group {pid} of {process} has ended and the group still has members, but mxv cannot prove they are the ones it started, so {verb} did not signal them and kept the record"
        )?;
    } else {
        write!(
            formatter,
            "the process group {pid} of {process} still runs after SIGKILL"
        )?;
    }
    if not_started.is_empty() {
        Ok(())
    } else {
        write!(
            formatter,
            "; `mxv up` stopped what it had started and did not start {}",
            not_started.join(", ")
        )
    }
}

impl fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotCurrent => formatter.write_str(
                "the command names no workspace, and the current directory is in no workspace",
            ),
            Self::Running {
                workspace,
                processes,
            } => write!(
                formatter,
                "the workspace {workspace} has running units: {}",
                processes.join(", ")
            ),
            Self::Volumes {
                workspace, volumes, ..
            } => write!(
                formatter,
                "the workspace {workspace} has docker volumes, which may hold data: {}",
                listed(volumes)
            ),
            Self::VolumeRenamed { .. }
            | Self::Unrunnable { .. }
            | Self::BuildFailed { .. }
            | Self::BuildUnstartable { .. }
            | Self::BuildTimedOut { .. } => self.fmt_transition(formatter),
            Self::ManifestMissing {
                checkout,
                workspace,
            } => write!(
                formatter,
                "the workspace has no manifest: neither {} nor {} exists",
                seen(workspace),
                seen(&checkout.join(MANIFEST_FILE))
            ),
            Self::Manifest { error, .. } => error.fmt(formatter),
            Self::UnknownProcess { workspace, process } => write!(
                formatter,
                "the workspace {workspace} has no unit named {}",
                in_quotes(process)
            ),
            Self::Exited {
                process,
                code,
                signal,
                ..
            } => match (code, signal) {
                (Some(code), _) => write!(
                    formatter,
                    "the unit {process} exited with code {code} before it was ready"
                ),
                (None, Some(signal)) => write!(
                    formatter,
                    "signal {signal} ended the unit {process} before it was ready"
                ),
                (None, None) => write!(formatter, "the unit {process} ended before it was ready"),
            },
            Self::NotReady {
                process,
                waited,
                seconds,
                log,
                started_by,
                ..
            } => fmt_not_ready(
                formatter,
                process,
                waited,
                *seconds,
                (log.as_deref(), *started_by),
            ),
            Self::ForeignListener {
                process,
                port,
                number,
                pid: Some(pid),
                started_by,
                ..
            } => write!(
                formatter,
                "a connection to {port} (port {number}) succeeded, and the process {pid}, which is not part of {process}, listens on it, {}",
                stopped_or_running(*started_by, process)
            ),
            Self::ForeignListener {
                process,
                port,
                number,
                pid: None,
                started_by,
                ..
            } => write!(
                formatter,
                "a connection to {port} (port {number}) succeeded, and no process of {process}'s group listens on it, which means that another program holds the port, {}",
                stopped_or_running(*started_by, process)
            ),
            Self::DetachedListener {
                process,
                port,
                number,
                pid,
                ..
            } => write!(
                formatter,
                "the process {pid}, which {process} started, listens on {port} (port {number}) and left {process}'s process group, so `mxv down` could not stop it; mxv stopped both"
            ),
            Self::Unstoppable {
                process,
                pid,
                unverified,
                not_started,
            } => fmt_unstoppable(formatter, process, *pid, *unverified, not_started),
            Self::PortTaken {
                workspace,
                process,
                port,
                number,
                holders,
            } if holders.is_empty() => write!(
                formatter,
                "port {number}, which the workspace {workspace} holds for {port}, is taken by a program outside the workspace, so {process} did not start"
            ),
            Self::PortTaken {
                workspace,
                process,
                port,
                number,
                holders,
            } => write!(
                formatter,
                "port {number}, which the workspace {workspace} holds for {port}, is taken, and the process groups of its own units {} still run and may hold it, so {process} did not start",
                holders.join(", ")
            ),
            Self::UnknownPort { workspace, port } => write!(
                formatter,
                "the manifest of the workspace {workspace} declares no port named {}",
                in_quotes(port)
            ),
            Self::PermissionsNotGranted {
                repository,
                paths,
                asks,
                declined,
                ..
            } => fmt_not_granted(formatter, repository, paths, asks, *declined),
            Self::StillNeeded {
                unit, by, unknown, ..
            } => fmt_still_needed(formatter, unit, by, unknown),
            Self::Secret { failure, .. } => fmt_secret(formatter, &failure.failure),
        }
    }
}

/// Writes the message of [`RunFailure::StillNeeded`].
fn fmt_still_needed(
    formatter: &mut fmt::Formatter<'_>,
    unit: &str,
    by: &[String],
    unknown: &[String],
) -> fmt::Result {
    write!(
        formatter,
        "the running units {} depend on {unit}, so `mxv down` kept it running",
        by.join(", ")
    )?;
    if unknown.is_empty() {
        Ok(())
    } else {
        write!(
            formatter,
            "; phase cannot tell the state of {}, so it counts them as running",
            unknown.join(", ")
        )
    }
}
