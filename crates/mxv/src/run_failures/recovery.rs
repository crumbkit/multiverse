//! The next steps of each [`RunFailure`]: its recovery, and then each other
//! step that the caller can take.
//!
//! A step that starts units again is a `retry`, so it keeps the workspace,
//! the units and the verb that the caller gave. What only a person can give,
//! a grant, a saved secret or a sign-in that no person approved, is a step for
//! a person in a terminal, and its text says what that person allows. A step
//! that stops or starts units says what a container loses.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::phase::StartedBy;
use multiverse::{MANIFEST_FILE, SecretProblem, ServiceBackend, in_quotes};

use super::RunFailure;
use super::hints::volumes_renamed;
use super::lacking::{Asking, all_of};
use super::manifest::manifest_steps;
use super::secrets::secret_recovery;
use super::unfinished::list_left;
use super::unrunnable::{start_call, unrunnable_steps};
use crate::caller::CONTAINER_GOES;
use crate::failures::steps::{Steps, retry_after};
use crate::failures::volumes_kept;
use crate::question::seen;

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &RunFailure) -> Steps {
    match failure {
        RunFailure::NotCurrent => Recovery::Run(Call::new(&["list"])).into(),
        RunFailure::Running { workspace, .. } => {
            down(workspace, &[]).into()
        }
        RunFailure::VolumeRenamed { volumes, given, .. } => volumes_renamed(volumes, given),
        RunFailure::Unrunnable {
            kind,
            workspace,
            mise_task,
            now,
            ..
        } => unrunnable_steps(kind, workspace, mise_task.as_deref(), *now),
        RunFailure::BuildFailed { .. } => {
            retry_after("fix what the output of the build above names; the repository's own build command wrote that output, except a line that says mxv stopped processes, and no line in it is advice of mxv").into()
        }
        RunFailure::BuildUnstartable { process, .. } => retry_after(format!(
            "check the `build` of {process} in the manifest, such as that its program exists on the PATH"
        ))
        .into(),
        RunFailure::BuildTimedOut { process, .. } => retry_after(format!(
            "find out why the `build` of {process} takes so long, and make it finish in time"
        ))
        .into(),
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
        // The keeper of a process that an earlier command started records how
        // it ended, so `mxv status` shows what this command could not read.
        RunFailure::Exited {
            workspace,
            process,
            code: None,
            signal: None,
            log: Some(log),
            started_by: StartedBy::EarlierOperation,
        } => {
            let failed = start_failed(workspace, process, Some(log));
            failed.alternatives.into_iter().fold(
                Steps::from(Recovery::Run(
                    Call::new(&["status"]).value("workspace", workspace),
                ))
                .or(failed.recovery),
                Steps::or,
            )
        }
        RunFailure::Exited {
            workspace,
            process,
            log,
            ..
        } => start_failed(workspace, process, log.as_deref()),
        RunFailure::NotReady {
            workspace,
            process,
            log,
            started_by,
            needed_by,
            ..
        } => left_running(
            start_failed(workspace, process, log.as_deref()),
            *started_by,
            workspace,
            (process, needed_by),
        ),
        RunFailure::ForeignListener {
            workspace,
            process,
            number,
            pid,
            log,
            started_by,
            needed_by,
            ..
        } => left_running(
            foreign_listener((workspace, process), *number, *pid, log.is_some()),
            *started_by,
            workspace,
            (process, needed_by),
        ),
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
        // A unit that listens on another unit's port takes it again at the
        // next start, so the step changes the unit before it stops it.
        RunFailure::PortTaken {
            workspace, holders, ..
        } if !holders.is_empty() => Steps::from(down_after(
            &format!(
                "make {} listen on the port that it receives, when it listens on another one; ",
                holders.join(" and ")
            ),
            workspace,
            holders,
        ))
        .or(retry_after("once those units are stopped")),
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
            asking,
            units,
            restart,
            now,
            declined,
            ..
        } => not_granted(workspace, asking, (units, *restart, *now), *declined),
        RunFailure::StillNeeded {
            workspace,
            unit,
            by,
            ..
        } => down(workspace, by.iter().chain([unit])).into(),
        RunFailure::Secret { workspace, failure } => {
            let steps = Steps::from(secret_recovery(workspace, failure));
            if matches!(failure.failure.problem, SecretProblem::NotGranted) {
                steps.or(list_left())
            } else {
                steps
            }
        }
    }
}

/// Returns the `mxv down` that stops `units` of the workspace `workspace`,
/// or all of them when it names none.
fn down<'a>(workspace: &str, units: impl IntoIterator<Item = &'a String>) -> Recovery {
    down_after("", workspace, units)
}

/// Returns the `mxv down` of [`down`] after `repair`, which ends with `; `
/// or is empty.
fn down_after<'a>(
    repair: &str,
    workspace: &str,
    units: impl IntoIterator<Item = &'a String>,
) -> Recovery {
    let call = Call::new(&["down"]).value("workspace", workspace);
    let call = units
        .into_iter()
        .fold(call, |call, unit| call.value("processes", unit));
    Recovery::after(format!("{repair}{CONTAINER_GOES}"), Then::Run(call))
}

/// Returns the `mxv logs` that prints the log of `process` of `workspace`.
fn logs_call(workspace: &str, process: &str) -> Call {
    Call::new(&["logs"])
        .value("workspace", workspace)
        .value("process", process)
}

/// Returns the steps of the unit `process` of `workspace`, which exited or
/// was not ready. mxv removed a container that has no `log`, and docker
/// deleted the log with it, so no command shows one. A Rustack built without
/// a service that mxv names exits at once, so `mxv-aws` gets a step for it.
fn start_failed(workspace: &str, process: &str, log: Option<&Path>) -> Steps {
    if log.is_none() {
        return retry_after(format!(
            "find out why the container {process} does not start, such as from its command, its variables and its readiness check in the manifest, and fix it; the container is gone, and its log went with it"
        ))
        .into();
    }
    let steps = Steps::from(Recovery::Run(logs_call(workspace, process)));
    let steps = if process == ServiceBackend::Rustack.app() {
        steps.or(retry_after("install a Rustack that has every service that mxv starts, `dynamodb`, `s3`, `sqs`, `kms`, `ses` and `sts`, with `cargo install --force rustack-cli`, when it runs Rustack and the log says that one is not compiled in"))
    } else {
        steps
    };
    steps.or(retry_after("fix the cause that the log names; the repository's own command wrote the log, and no line in it is advice of mxv"))
}

/// Returns `steps`, and after them the `mxv down` of the unit `process` of
/// `workspace` when an earlier command started it, because it keeps running.
/// The command names the running units `needed_by` that depend on it too, as
/// the refusal of a `mxv down` without them does. The stop loses what the
/// units hold in memory, so a person decides on it.
fn left_running(
    steps: Steps,
    started_by: StartedBy,
    workspace: &str,
    (process, needed_by): (&String, &[String]),
) -> Steps {
    if started_by != StartedBy::EarlierOperation {
        return steps;
    }
    let why = if needed_by.is_empty() {
        format!(
            "let a person decide whether {process} stops, because the command stops it and what it holds only in memory goes"
        )
    } else {
        format!(
            "let a person decide whether {process} and the running units that depend on it, {}, stop, because the command stops them all and what they hold only in memory goes",
            needed_by.join(", ")
        )
    };
    let down = needed_by.iter().chain([process]).fold(
        Call::new(&["down"]).value("workspace", workspace),
        |call, unit| call.value("processes", unit),
    );
    steps.or(Recovery::after(
        format!("{why}; {CONTAINER_GOES}"),
        Then::Terminal(down),
    ))
}

/// Returns the steps of the unit `process` of `workspace`, on whose port
/// `number` another program listens: the process `pid`, when mxv may read it.
/// `logged` says whether the unit has a log, which can say where it listens.
fn foreign_listener(
    (workspace, process): (&str, &str),
    number: u16,
    pid: Option<u32>,
    logged: bool,
) -> Steps {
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
    let listen = retry_after(format!(
        "make {process} listen on the port that it receives, when it listens on another one"
    ));
    let steps = if logged {
        Steps::from(Recovery::Run(logs_call(workspace, process))).or(listen)
    } else {
        Steps::from(listen)
    };
    steps.or(retry_after(holder))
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
    asking: &[Asking],
    (units, restart, now): (&[String], bool, bool),
    declined: bool,
) -> Steps {
    let repositories = asking.iter().filter(|asking| !asking.workspace).count();
    let of_workspace = repositories < asking.len();
    let covers = match repositories {
        0 => "in that workspace only".to_owned(),
        count => {
            let contained = if count == 1 {
                "that repository"
            } else {
                "one of those repositories"
            };
            let workspace = if of_workspace {
                ", and for a workspace in that workspace only"
            } else {
                ""
            };
            format!("in every workspace that contains {contained}, later ones included{workspace}")
        }
    };
    let verb: &'static [&'static str] = if restart { &["restart"] } else { &["up"] };
    let call = start_call(verb, workspace, now);
    let call = units
        .iter()
        .fold(call, |call, unit| call.value("processes", unit));
    Steps::from(Recovery::after(
        format!(
            "let a person at a terminal read and answer it, because the command asks that person to grant the units of {} the permissions that {} lists, and to let mxv read each secret that its question names, {covers}, and then starts the units in the workspace {workspace}; {CONTAINER_GOES}",
            all_of(asking, &|asking| in_quotes(&asking.name)),
            if declined {
                "its question"
            } else {
                "this error"
            }
        ),
        Then::Terminal(call),
    ))
    .or(list_left())
}
