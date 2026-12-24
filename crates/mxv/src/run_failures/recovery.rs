//! The next steps of each [`RunFailure`]: its recovery, and then each other
//! step that the caller can take.
//!
//! A step that starts units again is a `retry`, so it keeps the workspace,
//! the units and the verb that the caller gave. What only a person can give,
//! a grant, a sign-in or a saved secret, is a step for a person in a
//! terminal, and its text says what that person allows.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::{MANIFEST_FILE, printable};

use super::RunFailure;
use super::hints::volumes_renamed;
use super::manifest::manifest_steps;
use super::secrets::secret_recovery;
use super::unrunnable::unrunnable_steps;
use crate::failures::steps::{Steps, retry_after};
use crate::failures::volumes_kept;
use crate::question::seen;

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &RunFailure) -> Steps {
    match failure {
        RunFailure::NotCurrent => Recovery::Run(Call::new(&["list"])).into(),
        RunFailure::Running { workspace, .. } => {
            Recovery::Run(Call::new(&["down"]).value("workspace", workspace)).into()
        }
        RunFailure::VolumeRenamed { volumes, given, .. } => volumes_renamed(volumes, given),
        RunFailure::Unrunnable {
            kind, workspace, ..
        } => unrunnable_steps(kind, workspace),
        RunFailure::BuildFailed { .. } => {
            retry_after("fix what the output of the build above names").into()
        }
        RunFailure::BuildUnstartable { process, .. } => retry_after(format!(
            "check the `build` of {process} in the manifest, such as that its program exists on the PATH"
        ))
        .into(),
        RunFailure::BuildTimedOut { process, .. } => Steps::from(retry_after(format!(
            "find out why the `build` of {process} takes so long, and make it finish in time"
        )))
        .or(retry_after(format!(
            "run the `build` of {process} by hand under `deadband run`, so that less is left to build"
        ))),
        RunFailure::Volumes {
            workspace, flags, ..
        } => volumes_kept(workspace, *flags),
        RunFailure::ManifestMissing {
            checkout,
            workspace,
        } => Steps::from(retry_after(format!(
            "write an {MANIFEST_FILE} at the root of {} that declares the app's units",
            seen(checkout)
        )))
        .or(retry_after(format!(
            "write a workspace manifest at {} that declares the app's units",
            seen(workspace)
        ))),
        RunFailure::Manifest { error, workspace } => manifest_steps(error, workspace.as_deref()),
        RunFailure::UnknownProcess { workspace, .. } => {
            Recovery::Run(Call::new(&["status"]).value("workspace", workspace)).into()
        }
        RunFailure::Exited {
            workspace,
            process,
            log,
            ..
        }
        | RunFailure::NotReady {
            workspace,
            process,
            log,
            ..
        } => start_failed(workspace, process, log.as_deref()),
        RunFailure::ForeignListener {
            process,
            number,
            pid,
            ..
        } => foreign_listener(process, *number, *pid),
        RunFailure::DetachedListener { process, .. } => retry_after(format!(
            "make {process} keep the program that listens in its own process group, such as by running the program in the foreground without detaching it"
        ))
        .into(),
        RunFailure::Unstoppable {
            process,
            pid,
            unverified,
            ..
        } => unstoppable(process, *pid, *unverified),
        RunFailure::PortTaken {
            workspace, holders, ..
        } if !holders.is_empty() => down(workspace, holders).into(),
        RunFailure::PortTaken {
            workspace, port, ..
        } => Recovery::Run(
            Call::new(&["ports", "reset"])
                .value("workspace", workspace)
                .value("ports", port),
        )
        .into(),
        RunFailure::UnknownPort { workspace, .. } => {
            Recovery::Run(Call::new(&["show"]).value("names", workspace)).into()
        }
        RunFailure::PermissionsNotGranted {
            workspace,
            repository,
            units,
            restart,
            declined,
            ..
        } => not_granted(workspace, repository, units, *restart, *declined),
        RunFailure::StillNeeded {
            workspace,
            unit,
            by,
            ..
        } => down(workspace, by.iter().chain([unit])).into(),
        RunFailure::Secret { workspace, failure } => secret_recovery(workspace, failure).into(),
    }
}

/// Returns the `mxv down` that stops `units` of the workspace `workspace`.
fn down<'a>(workspace: &str, units: impl IntoIterator<Item = &'a String>) -> Recovery {
    let call = Call::new(&["down"]).value("workspace", workspace);
    Recovery::Run(
        units
            .into_iter()
            .fold(call, |call, unit| call.value("processes", unit)),
    )
}

/// Returns the steps of the unit `process` of `workspace`, which exited or
/// was not ready. mxv removed a container that has no `log`, and docker
/// deleted the log with it, so no command shows one.
fn start_failed(workspace: &str, process: &str, log: Option<&Path>) -> Steps {
    if log.is_none() {
        return retry_after(format!(
            "find out why the container {process} does not start, such as from its command, its variables and its readiness check in the manifest, and fix it; the container is gone, and its log went with it"
        ))
        .into();
    }
    let logs = Call::new(&["logs"])
        .value("workspace", workspace)
        .value("process", process);
    Steps::from(Recovery::Run(logs)).or(retry_after("fix the cause that the log names"))
}

/// Returns the steps of the unit `process`, on whose port `number` another
/// program listens: the process `pid`, when mxv may read it.
fn foreign_listener(process: &str, number: u16, pid: Option<u32>) -> Steps {
    let holder = match pid {
        Some(pid) => format!(
            "look at the process {pid}, which listens on port {number}, with `ps -p {pid}`, and stop it when it is yours and nothing needs it"
        ),
        None => {
            format!(
                "ask the other user of this machine whose program listens on port {number} to stop it"
            )
        }
    };
    Steps::from(retry_after(format!(
        "make {process} listen on the port that it receives, when it listens on another one"
    )))
    .or(retry_after(holder))
}

/// Returns the step of the process group `pid` of `process`, which outlived
/// SIGKILL, or which mxv did not signal because it is `unverified`.
fn unstoppable(process: &str, pid: u32, unverified: bool) -> Steps {
    retry_after(if unverified {
        format!(
            "look at the process group {pid} with `ps -g {pid}`, and stop it by hand when it is what is left of {process}"
        )
    } else {
        format!(
            "look at the process group {pid} with `ps -g {pid}`, and wait until it ends, because SIGKILL ends it once the system lets go of it"
        )
    })
    .into()
}

/// Returns the steps of units that no person granted what they ask for. Only
/// a person at a terminal can grant, because `up` and `restart` ask there
/// and no flag or variable approves a grant.
/// The message lists the permissions unless that person `declined` them, and
/// then only the question of the command does.
fn not_granted(
    workspace: &str,
    repository: &str,
    units: &[String],
    restart: bool,
    declined: bool,
) -> Steps {
    let verb: &'static [&'static str] = if restart { &["restart"] } else { &["up"] };
    let call = Call::new(verb).value("workspace", workspace);
    let call = units
        .iter()
        .fold(call, |call, unit| call.value("processes", unit));
    Steps::from(Recovery::after(
        format!(
            "let a person at a terminal read and answer it, because the command asks that person to grant the units of the repository {}, in the workspace {workspace}, the permissions that {} lists",
            printable(repository),
            if declined {
                "its question"
            } else {
                "this error"
            }
        ),
        Then::Terminal(call),
    ))
    .or(Recovery::Run(Call::new(&["grant"]).flag("list")))
}
