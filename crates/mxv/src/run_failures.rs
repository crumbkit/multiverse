//! The failures of the process verbs `up`, `down`, `restart`, `status` and
//! `logs`, and of `remove` while processes run, each with a stable code and
//! a next step (CLI-3).

use std::fmt;
use std::path::{Path, PathBuf};

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery, Then};
use multiverse::host_binary::BinaryRefusalCode;
use multiverse::{
    Allow, BindTarget, MANIFEST_FILE, ManifestError, ManifestProblem, ProvidedBind, RefusedBind,
    SecretFailure, SecretProblem, UnrunnableKind, Waited,
};

use crate::failures::{remove_volumes_line, shown};

#[cfg(test)]
mod tests;

/// The code of a process verb that names no workspace, run outside every
/// workspace.
pub const WORKSPACE_NOT_CURRENT: Code = Code::from_spelling("mxv::workspace::not_current");
/// The code of a removal that running processes stop.
pub const WORKSPACE_RUNNING: Code = Code::from_spelling("mxv::workspace::running");
/// The code of `mxv add` to a workspace of one checkout whose containers'
/// volumes hold data under the names that adding a checkout prefixes.
pub const VOLUME_RENAMED: Code = Code::from_spelling("mxv::volume::renamed");
/// The code of a unit name that phase cannot run, such as one with an
/// uppercase letter.
pub const MANIFEST_UNIT_NAME: Code = Code::from_spelling("mxv::manifest::unit_name");
/// The code of a manifest that phase cannot run, such as one whose process
/// sets `PATH`.
pub const MANIFEST_UNRUNNABLE: Code = Code::from_spelling("mxv::manifest::unrunnable");
/// The code of a plan whose native service runs a server that the PATH of
/// host processes lacks.
pub const SERVICE_BINARY_MISSING: Code = Code::from_spelling("mxv::service::binary_missing");
/// The code of a plan whose native service runs a server older than the
/// oldest version mxv drives.
pub const SERVICE_BINARY_TOO_OLD: Code = Code::from_spelling("mxv::service::binary_too_old");
/// The code of a plan whose PostgreSQL cluster another major version made.
pub const POSTGRES_CLUSTER_VERSION: Code = Code::from_spelling("mxv::postgres::cluster_version");
/// The code of a removal that the workspace's docker volumes stop.
pub const WORKSPACE_VOLUMES: Code = Code::from_spelling("mxv::workspace::volumes");
/// The code of a checkout without an `mxv.toml`.
pub const MANIFEST_NOT_FOUND: Code = Code::from_spelling("mxv::manifest::not_found");
/// The code of a manifest key that the schema does not declare.
pub const MANIFEST_UNKNOWN_KEY: Code = Code::from_spelling("mxv::manifest::unknown_key");
/// The code of a manifest whose `version` a later version of mxv reads.
pub const MANIFEST_NEWER: Code = Code::from_spelling("mxv::manifest::newer");
/// The code of a manifest section that a later version of mxv reads.
pub const MANIFEST_RESERVED: Code = Code::from_spelling("mxv::manifest::reserved");
/// The code of a manifest that is not valid TOML of the schema.
pub const MANIFEST_INVALID: Code = Code::from_spelling("mxv::manifest::invalid");
/// The code of a manifest that exists and cannot be read.
pub const MANIFEST_UNREADABLE: Code = Code::from_spelling("mxv::manifest::unreadable");
/// The code of two manifests of a workspace with several checkouts that
/// declare the same merged name.
pub const MANIFEST_NAME_CLASH: Code = Code::from_spelling("mxv::manifest::name_clash");
/// The code of a process's `starmap` file that is missing, is a symbolic
/// link, is not a regular file, or reaches outside its checkout.
pub const MANIFEST_STARMAP_FILE: Code = Code::from_spelling("mxv::manifest::starmap_file");
/// The code of a provided variable of a process's starmap file whose bind
/// names a unit or a port that the workspace's manifest does not have.
pub const MANIFEST_PROVIDED_UNKNOWN: Code = Code::from_spelling("mxv::manifest::provided_unknown");
/// The code of a process's starmap file that does not parse.
pub const MANIFEST_STARMAP_INVALID: Code = Code::from_spelling("mxv::manifest::starmap_invalid");
/// The code of a start whose dependency plan fails one of its checks, such
/// as a provided variable that the plan leaves unset.
pub const PLAN_CHECK: Code = Code::from_spelling("mxv::plan::check");
/// The code of a process name that the workspace does not know.
pub const PROCESS_NOT_FOUND: Code = Code::from_spelling("mxv::process::not_found");
/// The code of a process that exited before it was ready.
pub const PROCESS_EXITED: Code = Code::from_spelling("mxv::process::exited");
/// The code of a process that missed its readiness timeout.
pub const PROCESS_NOT_READY: Code = Code::from_spelling("mxv::process::not_ready");
/// The code of a process whose readiness port another program answered.
pub const PROCESS_FOREIGN_LISTENER: Code = Code::from_spelling("mxv::process::foreign_listener");
/// The code of a listen port that a descendant of a process holds from
/// outside the process's group.
pub const PROCESS_DETACHED_LISTENER: Code = Code::from_spelling("mxv::process::detached_listener");
/// The code of a process group that outlived SIGKILL.
pub const PROCESS_UNSTOPPABLE: Code = Code::from_spelling("mxv::process::unstoppable");
/// The code of a `build` that ended with a status other than 0.
pub const BUILD_FAILED: Code = Code::from_spelling("mxv::build::failed");
/// The code of a `build` that could not start.
pub const BUILD_UNSTARTABLE: Code = Code::from_spelling("mxv::build::unstartable");
/// The code of a `build` that outlived its deadline.
pub const BUILD_TIMED_OUT: Code = Code::from_spelling("mxv::build::timed_out");
/// The code of a task name that no manifest and no mise listing holds.
pub const TASK_UNKNOWN: Code = Code::from_spelling("mxv::task::unknown");
/// The code of a task name that several checkouts hold.
pub const TASK_AMBIGUOUS: Code = Code::from_spelling("mxv::task::ambiguous");
/// The code of a stored port that something outside the workspace holds.
pub const PORT_TAKEN: Code = Code::from_spelling("mxv::port::taken");
/// The code of a port name that the manifest does not declare.
pub const PORT_NOT_FOUND: Code = Code::from_spelling("mxv::port::not_found");
/// The code of a unit whose permissions no person granted.
pub const PERMISSIONS_NOT_GRANTED: Code = Code::from_spelling("mxv::permissions::not_granted");
/// The code of a unit that `mxv down` kept, because running units need it.
pub const PROCESS_STILL_NEEDED: Code = Code::from_spelling("mxv::process::still_needed");
/// The code of a unit that did not start, because no person granted it a
/// secret reference that its starmap file names.
pub const SECRET_NOT_GRANTED: Code = Code::from_spelling("mxv::secret::not_granted");
/// The code of a unit that did not start, because the store of one of its
/// secrets could not give the value in time.
pub const SECRET_UNAVAILABLE: Code = Code::from_spelling("mxv::secret::unavailable");
/// The code of a unit that did not start, because the manifest's `env`
/// writes a value for a variable that its starmap file declares a secret.
pub const SECRET_SET_IN_MANIFEST: Code = Code::from_spelling("mxv::secret::set_in_manifest");

/// Every code that a [`RunFailure`] or a `mxv run` failure returns.
pub(crate) const CODES: &[Code<'static>] = &[
    WORKSPACE_NOT_CURRENT,
    WORKSPACE_RUNNING,
    WORKSPACE_VOLUMES,
    VOLUME_RENAMED,
    MANIFEST_UNIT_NAME,
    MANIFEST_UNRUNNABLE,
    SERVICE_BINARY_MISSING,
    SERVICE_BINARY_TOO_OLD,
    POSTGRES_CLUSTER_VERSION,
    MANIFEST_NOT_FOUND,
    MANIFEST_UNKNOWN_KEY,
    MANIFEST_NEWER,
    MANIFEST_RESERVED,
    MANIFEST_INVALID,
    MANIFEST_UNREADABLE,
    MANIFEST_NAME_CLASH,
    MANIFEST_STARMAP_FILE,
    MANIFEST_PROVIDED_UNKNOWN,
    MANIFEST_STARMAP_INVALID,
    PLAN_CHECK,
    PROCESS_NOT_FOUND,
    PROCESS_EXITED,
    PROCESS_NOT_READY,
    PROCESS_FOREIGN_LISTENER,
    PROCESS_DETACHED_LISTENER,
    PROCESS_UNSTOPPABLE,
    BUILD_FAILED,
    BUILD_UNSTARTABLE,
    BUILD_TIMED_OUT,
    TASK_UNKNOWN,
    TASK_AMBIGUOUS,
    PORT_TAKEN,
    PORT_NOT_FOUND,
    PERMISSIONS_NOT_GRANTED,
    PROCESS_STILL_NEEDED,
    SECRET_NOT_GRANTED,
    SECRET_UNAVAILABLE,
    SECRET_SET_IN_MANIFEST,
];

/// A failure of a process verb.
#[derive(Debug)]
pub(crate) enum RunFailure {
    /// The command line names no workspace, and the current directory is
    /// in none.
    NotCurrent,
    /// The workspace's checkout has no `mxv.toml`.
    ManifestMissing {
        /// The checkout.
        checkout: PathBuf,
        /// The path of the workspace manifest, which does not exist either.
        workspace: PathBuf,
    },
    /// The manifest cannot be read or understood.
    Manifest(ManifestError),
    /// The workspace knows no process with the name.
    UnknownProcess {
        /// The workspace's name.
        workspace: String,
        /// The process's name.
        process: String,
    },
    /// A process's `build` ended with a status other than 0.
    BuildFailed {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The build's exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The signal that ended the build, or `None`.
        signal: Option<i32>,
    },
    /// A process's `build` could not start.
    BuildUnstartable {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// Why, in phase's words.
        reason: String,
    },
    /// A process's `build` outlived the deadline of the command's builds.
    BuildTimedOut {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// How many seconds the builds ran.
        seconds: u64,
    },
    /// Something outside the workspace holds a port that a process
    /// receives.
    PortTaken {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The workspace's processes whose groups still have members and
        /// may hold the port, or empty when none does.
        holders: Vec<String>,
    },
    /// The manifest declares no port with the name.
    UnknownPort {
        /// The workspace's name.
        workspace: String,
        /// The port's name.
        port: String,
    },
    /// A process exited before it was ready.
    Exited {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// Its exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The signal that ended it, or `None`.
        signal: Option<i32>,
        /// Its log, or `None` for a container, whose output docker keeps.
        log: Option<Box<Path>>,
    },
    /// A process missed its readiness timeout.
    NotReady {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// What `up` waited for.
        waited: Box<Waited>,
        /// The timeout in seconds.
        seconds: u64,
        /// Its log, or `None` for a container, whose output docker keeps.
        log: Option<Box<Path>>,
    },
    /// Another program answered on a process's readiness port.
    ForeignListener {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The process that holds the port, or `None` when mxv may not
        /// read its descriptors.
        pid: Option<u32>,
        /// The process's log, or `None` for a container, whose output
        /// docker keeps.
        log: Option<Box<Path>>,
    },
    /// A descendant of a process that left the process's group held its
    /// listen port, so `up` stopped both.
    DetachedListener {
        /// The workspace's name.
        workspace: String,
        /// The process.
        process: String,
        /// The port's name.
        port: String,
        /// The host port.
        number: u16,
        /// The descendant.
        pid: u32,
        /// The process's log, or `None` for a container, whose output
        /// docker keeps.
        log: Option<Box<Path>>,
    },
    /// A process group outlived SIGKILL, or `down` left it alone because
    /// it could not prove the group its own.
    Unstoppable {
        /// The process.
        process: String,
        /// Its process group's id.
        pid: u32,
        /// Whether `down` left the group without signalling it, because
        /// the process that led it has ended and nothing proves that the
        /// members left in it are the ones `up` started.
        unverified: bool,
        /// The units that an `up` which found the group did not start, or
        /// none for `down`.
        not_started: Vec<String>,
    },
    /// The workspace has running processes, so `remove` refuses.
    Running {
        /// The workspace's name.
        workspace: String,
        /// The running processes.
        processes: Vec<String>,
    },
    /// `mxv add` would prefix the names of volumes that hold the data of
    /// the workspace's one checkout, so its containers would start on
    /// empty volumes and the old ones would sit unused.
    VolumeRenamed {
        /// The workspace's name.
        workspace: String,
        /// The volumes, each with its old and new docker name.
        volumes: Vec<multiverse::RenamedVolume>,
    },
    /// The workspace's plan cannot be run by phase.
    Unrunnable {
        /// What kind of problem it is, boxed so that the failure stays
        /// small.
        kind: Box<UnrunnableKind>,
        /// The workspace's name.
        workspace: String,
        /// The unit at fault, or `None` when the fault is the manifest's.
        unit: Option<String>,
        /// What phase refused.
        message: String,
    },
    /// A selected host unit is new or asks for more than the grant of the
    /// workspace's repository, and no person at a terminal granted it, so
    /// the command built, stopped, started and ran nothing.
    PermissionsNotGranted {
        /// The workspace's name.
        workspace: String,
        /// The repository's name, such as its folder.
        repository: String,
        /// The repository's source directories.
        paths: Vec<PathBuf>,
        /// One sentence for each unit that asks for more, in plain words.
        asks: Vec<String>,
        /// Whether a person at a terminal answered something other than
        /// yes, rather than no person being able to answer.
        declined: bool,
    },
    /// `mxv down` kept a named unit running, because running units that it
    /// does not stop depend on it.
    StillNeeded {
        /// The workspace's name.
        workspace: String,
        /// The kept unit.
        unit: String,
        /// The running units that need it.
        by: Vec<String>,
        /// Those of `by` whose state phase cannot tell.
        unknown: Vec<String>,
    },
    /// `up` or `restart` left a unit out, because a required secret
    /// variable of its starmap file has no value: no person granted its
    /// reference, or its store could not give it. Every other unit
    /// started.
    Secret {
        /// The workspace's name.
        workspace: String,
        /// The unit, the variable and why, which holds no value.
        failure: Box<SecretFailure>,
    },
    /// The workspace has docker volumes, which may hold data, so `remove`
    /// keeps the workspace unless `--delete-volumes` allows deleting them.
    Volumes {
        /// The workspace's name.
        workspace: String,
        /// The volumes.
        volumes: Vec<String>,
        /// What the refused removal's flags allowed, which the recovery
        /// keeps.
        allow: Allow,
    },
}

/// The image whose `cp` copies a volume's data into another, pinned by tag.
const COPY_IMAGE: &str = "busybox:1.37.0";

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

/// Returns the recovery of the process `process` of `workspace`, which
/// exited or was not ready. mxv starts its own apps, such as
/// mxv-provision, with the workspace, and `up` takes no name of one, so
/// their hint runs `up` for the whole workspace.
fn start_failed(workspace: &str, process: &str) -> Recovery {
    if process.starts_with(multiverse::RESERVED_PREFIX) {
        Recovery::hint(format!(
            "run `mxv logs -w {workspace} {process}` to read what failed, fix it, and run `mxv up -w {workspace}` again"
        ))
    } else {
        Recovery::hint(format!(
            "fix the cause that the log names, and run `mxv up -w {workspace} {process}` again; `mxv logs -w {workspace} {process}` prints the log"
        ))
    }
}

impl Failure for RunFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::NotCurrent => WORKSPACE_NOT_CURRENT,
            Self::Running { .. } => WORKSPACE_RUNNING,
            Self::Volumes { .. } => WORKSPACE_VOLUMES,
            Self::VolumeRenamed { .. } => VOLUME_RENAMED,
            Self::Unrunnable { kind, .. } => unrunnable_code(kind),
            Self::ManifestMissing { .. } => MANIFEST_NOT_FOUND,
            Self::Manifest(error) => match error.problem {
                ManifestProblem::UnknownKey { .. } => MANIFEST_UNKNOWN_KEY,
                ManifestProblem::Newer { .. } => MANIFEST_NEWER,
                ManifestProblem::Reserved { .. } => MANIFEST_RESERVED,
                ManifestProblem::Unreadable { .. } => MANIFEST_UNREADABLE,
                ManifestProblem::UnitName { .. } => MANIFEST_UNIT_NAME,
                ManifestProblem::Unrunnable { .. } => MANIFEST_UNRUNNABLE,
                ManifestProblem::NameClash { .. } | ManifestProblem::ServiceClash { .. } => {
                    MANIFEST_NAME_CLASH
                }
                ManifestProblem::StarmapFile { .. } => MANIFEST_STARMAP_FILE,
                // The library marks the problem non-exhaustive, so a
                // problem that a later version adds reads as invalid until
                // mxv gives it a code of its own.
                ManifestProblem::Invalid { .. } => MANIFEST_INVALID,
                _ => MANIFEST_INVALID,
            },
            Self::UnknownProcess { .. } => PROCESS_NOT_FOUND,
            Self::Exited { .. } => PROCESS_EXITED,
            Self::NotReady { .. } => PROCESS_NOT_READY,
            Self::BuildFailed { .. } => BUILD_FAILED,
            Self::BuildUnstartable { .. } => BUILD_UNSTARTABLE,
            Self::BuildTimedOut { .. } => BUILD_TIMED_OUT,
            Self::ForeignListener { .. } => PROCESS_FOREIGN_LISTENER,
            Self::DetachedListener { .. } => PROCESS_DETACHED_LISTENER,
            Self::Unstoppable { .. } => PROCESS_UNSTOPPABLE,
            Self::PortTaken { .. } => PORT_TAKEN,
            Self::UnknownPort { .. } => PORT_NOT_FOUND,
            Self::PermissionsNotGranted { .. } => PERMISSIONS_NOT_GRANTED,
            Self::StillNeeded { .. } => PROCESS_STILL_NEEDED,
            Self::Secret { failure, .. } => match failure.problem {
                SecretProblem::NotGranted => SECRET_NOT_GRANTED,
                SecretProblem::SetInManifest => SECRET_SET_IN_MANIFEST,
                // The library marks the problem non-exhaustive, so a
                // problem that a later version adds reads as unavailable.
                SecretProblem::Unavailable { .. } | _ => SECRET_UNAVAILABLE,
            },
        }
    }

    fn causes(&self) -> Vec<String> {
        if let Self::Unrunnable { kind, .. } = self {
            unrunnable_causes(kind)
        } else {
            Vec::new()
        }
    }

    fn recovery(&self) -> Recovery {
        match self {
            Self::NotCurrent => Recovery::Run(Call::new(&["list"])),
            Self::Running { workspace, .. } => {
                Recovery::Run(Call::new(&["down"]).value("workspace", workspace))
            }
            Self::VolumeRenamed { volumes, .. } => Recovery::hint(format!(
                "copy each volume's data into the volume that the container mounts after the add, {}, then delete each old volume, and run `mxv add` again; to drop the data instead, only delete the old volumes",
                volumes
                    .iter()
                    .map(|volume| format!(
                        "with `docker volume create{} -- {new}` and `docker run --rm -v {old}:/from -v {new}:/to {COPY_IMAGE} cp -a /from/. /to/` and `docker volume rm {old}`",
                        volume
                            .labels
                            .iter()
                            .map(|label| format!(" --label {}", crumbkit::help::quote(label)))
                            .collect::<String>(),
                        new = volume.new,
                        old = volume.old,
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
            Self::Unrunnable {
                kind, workspace, ..
            } => unrunnable_recovery(kind, workspace),
            Self::BuildFailed { .. } => Recovery::hint(
                "read the build's output above and fix the build, then run the command again; every running unit is still running",
            ),
            Self::BuildUnstartable { process, .. } => Recovery::hint(format!(
                "check the `build` of {process} in the manifest, such as that its program exists on the PATH, and run the command again"
            )),
            Self::BuildTimedOut { process, .. } => Recovery::hint(format!(
                "find out why the `build` of {process} takes so long, or run it by hand under `deadband run`, and then run the command again"
            )),
            Self::Volumes {
                workspace, allow, ..
            } => Recovery::hint(format!(
                "copy out any data you need from the volumes, then run `{}`, which deletes them",
                remove_volumes_line(workspace, *allow)
            )),
            Self::ManifestMissing {
                checkout,
                workspace,
            } => Recovery::hint(format!(
                "write a workspace manifest at {} or an {MANIFEST_FILE} at the root of {} that declares the app's units",
                shown(workspace),
                shown(checkout)
            )),
            Self::Manifest(error) => manifest_recovery(error),
            Self::UnknownProcess { workspace, .. } => {
                Recovery::Run(Call::new(&["status"]).value("workspace", workspace))
            }
            Self::Exited {
                workspace, process, ..
            }
            | Self::NotReady {
                workspace, process, ..
            } => start_failed(workspace, process),
            Self::ForeignListener {
                workspace,
                process,
                number,
                pid: Some(pid),
                ..
            } => Recovery::hint(format!(
                "stop the process {pid}, which listens on port {number}, or make {process} listen on the port it receives, and run `mxv up -w {workspace} {process}` again"
            )),
            Self::ForeignListener {
                workspace,
                process,
                number,
                pid: None,
                ..
            } => Recovery::hint(format!(
                "stop the program of another user that listens on port {number}, or make {process} listen on the port it receives, and run `mxv up -w {workspace} {process}` again"
            )),
            Self::DetachedListener {
                workspace, process, ..
            } => Recovery::hint(format!(
                "make {process} keep the program that listens in its own process group, such as by running the program in the foreground without detaching it, and run `mxv up -w {workspace} {process}` again"
            )),
            Self::Unstoppable {
                pid, not_started, ..
            } => Recovery::hint(if not_started.is_empty() {
                format!("find the process group {pid} with `ps -g {pid}` and stop it by hand")
            } else {
                format!(
                    "find the process group {pid} with `ps -g {pid}` and stop it by hand, then run `mxv up` again"
                )
            }),
            Self::PortTaken {
                workspace, holders, ..
            } if !holders.is_empty() => Recovery::Run(holders.iter().fold(
                Call::new(&["down"]).value("workspace", workspace),
                |call, holder| call.value("processes", holder),
            )),
            Self::PortTaken {
                workspace, port, ..
            } => Recovery::Run(
                Call::new(&["ports", "reset"])
                    .value("workspace", workspace)
                    .value("ports", port),
            ),
            Self::UnknownPort { workspace, .. } => {
                Recovery::Run(Call::new(&["show"]).value("names", workspace))
            }
            // Only a person at a terminal can grant, because `up` asks there
            // and no flag or variable approves a grant.
            Self::PermissionsNotGranted { workspace, .. } => {
                Recovery::Terminal(Call::new(&["up"]).value("workspace", workspace))
            }
            Self::StillNeeded {
                workspace, unit, by, ..
            } => down_all(workspace, unit, by),
            Self::Secret { workspace, failure } => secret_recovery(workspace, failure),
        }
    }

    fn fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::NotCurrent => Vec::new(),
            Self::Running {
                workspace,
                processes,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("processes", FieldValue::list(processes.iter())),
            ],
            Self::Volumes {
                workspace, volumes, ..
            } => vec![
                Field::new("workspace", workspace),
                Field::new("volumes", FieldValue::list(volumes.iter())),
            ],
            Self::VolumeRenamed { .. }
            | Self::Unrunnable { .. }
            | Self::BuildFailed { .. }
            | Self::BuildUnstartable { .. }
            | Self::BuildTimedOut { .. } => self.transition_fields(),
            Self::ManifestMissing {
                checkout,
                workspace,
            } => vec![
                Field::new("path", shown(&checkout.join(MANIFEST_FILE))),
                Field::new("workspace_path", shown(workspace)),
            ],
            Self::Manifest(error) => manifest_fields(error),
            Self::UnknownProcess { workspace, process } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
            ],
            Self::Exited {
                workspace,
                process,
                code,
                signal,
                log,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("code", *code),
                Field::new("signal", *signal),
                Field::new("log", log.as_deref().map(shown)),
            ],
            Self::NotReady {
                workspace,
                process,
                waited,
                seconds,
                log,
            } => {
                let mut fields = vec![
                    Field::new("workspace", workspace),
                    Field::new("process", process),
                ];
                match &**waited {
                    Waited::Port { port, number } => {
                        fields.push(Field::new("port", port));
                        fields.push(Field::new("number", *number));
                    }
                    // A pattern that a message would not quote is left out
                    // of the fields too, because a consumer prints them.
                    Waited::Log { pattern } => fields.extend(
                        multiverse::is_quotable(pattern).then(|| Field::new("pattern", pattern)),
                    ),
                    _ => {}
                }
                fields.extend([
                    Field::new("timeout_seconds", *seconds),
                    Field::new("log", log.as_deref().map(shown)),
                ]);
                fields
            }
            Self::ForeignListener {
                workspace,
                process,
                port,
                number,
                pid,
                log,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("port", port),
                Field::new("number", *number),
                Field::new("pid", *pid),
                Field::new("log", log.as_deref().map(shown)),
            ],
            Self::DetachedListener {
                workspace,
                process,
                port,
                number,
                pid,
                log,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("port", port),
                Field::new("number", *number),
                Field::new("pid", *pid),
                Field::new("log", log.as_deref().map(shown)),
            ],
            Self::Unstoppable {
                process,
                pid,
                not_started,
                ..
            } => {
                let mut fields = vec![Field::new("process", process), Field::new("pid", *pid)];
                if !not_started.is_empty() {
                    fields.push(Field::new(
                        "not_started",
                        FieldValue::list(not_started.iter()),
                    ));
                }
                fields
            }
            Self::PortTaken {
                workspace,
                process,
                port,
                number,
                holders,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("port", port),
                Field::new("number", *number),
                Field::new("holders", FieldValue::list(holders.iter())),
            ],
            Self::UnknownPort { workspace, port } => {
                vec![Field::new("workspace", workspace), Field::new("port", port)]
            }
            Self::PermissionsNotGranted { .. } | Self::StillNeeded { .. } => self.grant_fields(),
            Self::Secret { workspace, failure } => secret_fields(workspace, failure),
        }
    }
}

impl RunFailure {
    /// Returns the fields of [`RunFailure::PermissionsNotGranted`] and
    /// [`RunFailure::StillNeeded`], and none for any other failure.
    fn grant_fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::PermissionsNotGranted {
                workspace,
                repository,
                paths,
                asks,
                declined,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("repository", repository),
                Field::new(
                    "paths",
                    FieldValue::list(paths.iter().map(|path| shown(path))),
                ),
                Field::new("asks", FieldValue::list(asks.iter())),
                Field::new("declined", *declined),
            ],
            Self::StillNeeded {
                workspace,
                unit,
                by,
                unknown,
            } => {
                let mut fields = vec![
                    Field::new("workspace", workspace),
                    Field::new("process", unit),
                    Field::new("needed_by", FieldValue::list(by.iter())),
                ];
                if !unknown.is_empty() {
                    fields.push(Field::new("unknown", FieldValue::list(unknown.iter())));
                }
                fields
            }
            Self::NotCurrent
            | Self::ManifestMissing { .. }
            | Self::Manifest(_)
            | Self::UnknownProcess { .. }
            | Self::BuildFailed { .. }
            | Self::BuildUnstartable { .. }
            | Self::BuildTimedOut { .. }
            | Self::PortTaken { .. }
            | Self::UnknownPort { .. }
            | Self::Exited { .. }
            | Self::NotReady { .. }
            | Self::ForeignListener { .. }
            | Self::DetachedListener { .. }
            | Self::Unstoppable { .. }
            | Self::Running { .. }
            | Self::VolumeRenamed { .. }
            | Self::Unrunnable { .. }
            | Self::Secret { .. }
            | Self::Volumes { .. } => Vec::new(),
        }
    }
}

/// Returns the code of a plan that phase cannot run, by its `kind`.
fn unrunnable_code(kind: &UnrunnableKind) -> Code<'static> {
    match kind {
        UnrunnableKind::ProvidedUnknown(_) => MANIFEST_PROVIDED_UNKNOWN,
        UnrunnableKind::StarmapInvalid { .. } => MANIFEST_STARMAP_INVALID,
        UnrunnableKind::ProvidedUnassigned(_) => MANIFEST_UNRUNNABLE,
        UnrunnableKind::Check(_) => PLAN_CHECK,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::Missing,
            ..
        } => SERVICE_BINARY_MISSING,
        UnrunnableKind::HostBinary { .. } => SERVICE_BINARY_TOO_OLD,
        UnrunnableKind::ClusterVersion => POSTGRES_CLUSTER_VERSION,
        // The library marks the kind non-exhaustive, so a kind that a
        // later version adds reads as unrunnable until mxv gives it a code
        // of its own.
        UnrunnableKind::Plan => MANIFEST_UNRUNNABLE,
        _ => MANIFEST_UNRUNNABLE,
    }
}

/// Returns the fields of a plan of `workspace` that phase cannot run, by
/// its `kind`: the variable, unit and port of the first bind that names no
/// port with every such bind under `binds`, the file of a starmap file that
/// does not parse, and otherwise the workspace, the unit and the message.
fn unrunnable_fields<'a>(
    kind: &'a UnrunnableKind,
    workspace: &'a str,
    unit: Option<&'a str>,
    message: &'a str,
) -> Vec<Field<'a>> {
    if let UnrunnableKind::ProvidedUnknown(binds) = kind {
        let first = binds.first();
        let (app, port) = unit_port(&first.target);
        vec![
            Field::new("unit", unit),
            Field::new("variable", &first.variable),
            Field::new("app", app),
            Field::new("port", port),
            Field::new(
                "binds",
                FieldValue::List(binds.iter().map(refused_bind).collect()),
            ),
        ]
    } else if let UnrunnableKind::ProvidedUnassigned(bind) = kind {
        let ProvidedBind {
            variable,
            app,
            port,
        } = &**bind;
        vec![
            Field::new("unit", unit),
            Field::new("variable", variable),
            Field::new("app", app),
            Field::new("port", port),
        ]
    } else if let UnrunnableKind::StarmapInvalid { file } = kind {
        // A file that the message would not quote is left out of the
        // fields too, because a consumer prints what they hold.
        let file = file
            .as_deref()
            .filter(|file| multiverse::quoted_path(file).is_quotable());
        let mut fields = vec![Field::new("unit", unit)];
        fields.extend(file.map(|file| Field::new("file", shown(file))));
        fields.push(Field::new("message", message));
        fields
    } else if let UnrunnableKind::Check(failures) = kind {
        let first = failures.first();
        vec![
            Field::new("unit", unit),
            Field::new("check", first.check.name()),
            Field::new("variable", first.variable.as_deref()),
            Field::new(
                "failures",
                FieldValue::List(failures.iter().map(check_failure).collect()),
            ),
        ]
    } else {
        vec![
            Field::new("workspace", workspace),
            Field::new("unit", unit),
            Field::new("message", message),
        ]
    }
}

/// The port that the `binds` field names for a bind that names no unit's
/// port, as mxv's refusals have always shown it.
const LISTEN: &str = "listen";

/// Returns the unit and port that `target` names, or an empty unit and
/// the port `listen` when it names no unit.
fn unit_port(target: &BindTarget) -> (&str, &str) {
    match target {
        BindTarget::Unit { app, port, .. } => (app, port),
        // A target added after this mxv names no unit either.
        BindTarget::Need(_) | BindTarget::Deployed { .. } | BindTarget::Unread | _ => ("", LISTEN),
    }
}

/// Returns the object of the `binds` field that describes `bind`. The
/// object keeps one shape for every target: a bind that names no unit has
/// an empty `app` and the port `listen`, and a bind that names no need has
/// no `need`, `repo` or `file`.
fn refused_bind(bind: &RefusedBind) -> FieldValue<'_> {
    let (app, port) = unit_port(&bind.target);
    let (checkout, need) = match &bind.target {
        BindTarget::Unit { checkout, .. } => (checkout.as_deref(), None),
        BindTarget::Need(need) => (need.deployed.as_deref(), Some(&**need)),
        BindTarget::Deployed { folder } => (Some(folder.as_str()), None),
        BindTarget::Unread | _ => (None, None),
    };
    FieldValue::object([
        ("unit", FieldValue::from(&bind.unit)),
        ("variable", FieldValue::from(&bind.variable)),
        ("app", FieldValue::from(app)),
        ("port", FieldValue::from(port)),
        // A checkout that a message would not quote, such as the folder of
        // a `[deployed.*]` table shaped like a token, is left out.
        (
            "checkout",
            FieldValue::from(checkout.filter(|checkout| multiverse::is_quotable(checkout))),
        ),
        (
            "need",
            FieldValue::from(need.map(|need| need.name.as_str())),
        ),
        (
            "repo",
            FieldValue::from(
                need.and_then(|need| need.missing_repo.as_ref())
                    .map(|repo| repo.origin.as_str()),
            ),
        ),
        ("file", FieldValue::from(need.map(|need| shown(&need.file)))),
        ("reason", FieldValue::from(&bind.reason)),
    ])
}

/// Returns the object of the `failures` field that describes `failure`.
fn check_failure(failure: &multiverse::needs::CheckFailure) -> FieldValue<'_> {
    FieldValue::object([
        ("check", FieldValue::from(failure.check.name())),
        ("unit", FieldValue::from(&failure.unit)),
        ("variable", FieldValue::from(failure.variable.as_deref())),
        ("reason", FieldValue::from(&failure.reason)),
    ])
}

/// Returns the causes of a plan that phase cannot run, by its `kind`: the
/// sentence of each bind that names no port, or of each failed check, when
/// there are several, and none otherwise, because the message already
/// says the one.
fn unrunnable_causes(kind: &UnrunnableKind) -> Vec<String> {
    match kind {
        UnrunnableKind::ProvidedUnknown(binds) if binds.len() > 1 => {
            binds.iter().map(|bind| bind.message.clone()).collect()
        }
        UnrunnableKind::Check(failures) if failures.len() > 1 => failures
            .iter()
            .map(multiverse::needs::CheckFailure::sentence)
            .collect(),
        UnrunnableKind::Check(_)
        | UnrunnableKind::ProvidedUnknown(_)
        | UnrunnableKind::ProvidedUnassigned(_)
        | UnrunnableKind::StarmapInvalid { .. }
        | UnrunnableKind::HostBinary { .. }
        | UnrunnableKind::ClusterVersion
        | UnrunnableKind::Plan => Vec::new(),
        _ => Vec::new(),
    }
}

/// Returns the start of the recovery of binds whose variables are
/// `variables`, one per bind: `change the bind of <variable> in the
/// starmap file` for one bind, and `change the binds of <variables> in
/// their starmap files` for several, naming each variable once, because
/// several processes can bind a variable of the same name.
fn change_binds(variables: &[&str]) -> String {
    let mut named: Vec<&str> = Vec::new();
    for variable in variables {
        if !named.contains(variable) {
            named.push(variable);
        }
    }
    if variables.len() == 1 {
        format!("change the bind of {} in the starmap file", joined(&named))
    } else {
        format!(
            "change the binds of {} in their starmap files",
            joined(&named)
        )
    }
}

/// Returns `names` joined as a person writes a list: `A`, `A and B`, or
/// `A, B and C`.
fn joined(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_owned(),
        None => String::new(),
    }
}

/// Returns the words of `mxv add` that adds the repository `origin` to
/// `workspace`.
fn add_words(workspace: &str, origin: &str) -> Vec<String> {
    ["add", "-w", workspace, "--repo", origin]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Returns the hint that tells the person to change the binds of
/// `variables`, one per bind, and how a bind names a unit and a port.
fn change_binds_hint(variables: &[&str], workspace: &str) -> String {
    format!(
        "{} to name a unit as `<unit>` for the process's own checkout or `<checkout>/<unit>` for another checkout, and one of its ports by its own manifest's name, or leave out `port` to name the port the unit listens on; `mxv status -w {workspace}` lists the units and `mxv show {workspace}` lists the checkouts and ports",
        change_binds(variables)
    )
}

/// A refused bind as its recovery sees it: the variable, the origin of
/// the repository that its need names when the workspace has no checkout
/// of it, and whether mxv left a password out of that origin.
type BindRepo<'a> = (&'a str, Option<&'a str>, bool);

/// Returns the recovery of refused binds of `workspace`. With no origin it
/// is the hint to change the binds. Otherwise it runs `mxv add` for each
/// origin, once: `mxv add` takes one repository, so the recovery runs it
/// for the last origin, after a repair that changes the binds that name no
/// missing repository and adds the other origins. When mxv left a password
/// out of an origin, the repair says that git's credential helper
/// supplies it.
fn binds_recovery(workspace: &str, binds: &[BindRepo<'_>]) -> Recovery {
    let mut origins: Vec<&str> = Vec::new();
    let mut without_password: Vec<&str> = Vec::new();
    for (_, repo, removed) in binds {
        let Some(origin) = *repo else { continue };
        if !origins.contains(&origin) {
            origins.push(origin);
        }
        if *removed && !without_password.contains(&origin) {
            without_password.push(origin);
        }
    }
    let others: Vec<&str> = binds
        .iter()
        .filter(|(_, repo, _)| repo.is_none())
        .map(|(variable, _, _)| *variable)
        .collect();
    let Some((last, rest)) = origins.split_last() else {
        return Recovery::hint(change_binds_hint(&others, workspace));
    };
    let add = Call::typed(add_words(workspace, last));
    let mut repairs: Vec<String> = Vec::new();
    if !without_password.is_empty() {
        repairs.push(format!(
            "mxv left the password out of {}, so set up git's credential helper to supply it",
            joined(&without_password)
        ));
    }
    if !others.is_empty() {
        repairs.push(format!("{}, as each cause names", change_binds(&others)));
    }
    repairs.extend(
        rest.iter()
            .map(|origin| format!("run `mxv {}`", add_words(workspace, origin).join(" "))),
    );
    if repairs.is_empty() {
        Recovery::Run(add)
    } else {
        Recovery::after(repairs.join("; then "), Then::Run(add))
    }
}

/// Returns the recovery of a plan of `workspace` that phase cannot run, by
/// its `kind`. A refusal of binds whose needs name repositories that the
/// workspace has no checkout of adds each repository with `mxv add`.
fn unrunnable_recovery(kind: &UnrunnableKind, workspace: &str) -> Recovery {
    match kind {
        UnrunnableKind::ProvidedUnknown(binds) => binds_recovery(
            workspace,
            &binds
                .iter()
                .map(|bind| {
                    let missing = match &bind.target {
                        BindTarget::Need(need) => need.missing_repo.as_ref(),
                        BindTarget::Unit { .. }
                        | BindTarget::Deployed { .. }
                        | BindTarget::Unread
                        | _ => None,
                    };
                    (
                        bind.variable.as_str(),
                        missing.map(|repo| repo.origin.as_str()),
                        missing.is_some_and(|repo| repo.credential_removed),
                    )
                })
                .collect::<Vec<_>>(),
        ),
        UnrunnableKind::ProvidedUnassigned(_) => Recovery::hint(format!(
            "run `mxv up -w {workspace}`, which gives each port of the workspace a host port, and the bind then resolves"
        )),
        UnrunnableKind::StarmapInvalid { file } => Recovery::hint(format!(
            "open the starmap file {} at each line that the message names and fix the problem that its code names, such as a malformed secret reference",
            file.as_deref().map_or_else(
                || "(not quoted)".to_owned(),
                |file| multiverse::quoted_path(file).to_string()
            )
        )),
        UnrunnableKind::Check(_) => Recovery::hint(
            "fix what each failed check names in the manifest or the unit's starmap file",
        ),
        UnrunnableKind::HostBinary { program, .. } => Recovery::hint(format!(
            "install {program} as the message says, so that it is on the PATH that `mxv up` runs with, and run `mxv up -w {workspace}` again"
        )),
        UnrunnableKind::ClusterVersion => Recovery::hint(format!(
            "put the PostgreSQL that made the cluster on PATH and run `mxv up -w {workspace}` again, run `mxv remove {workspace}`, which deletes the workspace with its cluster, or run `mxv down -w {workspace}`, delete the cluster's directory that the message names, which loses its data, and run `mxv up -w {workspace}`, which makes an empty cluster"
        )),
        UnrunnableKind::Plan => Recovery::hint("fix what the message names in the manifest"),
        _ => Recovery::hint("fix what the message names in the manifest"),
    }
}

/// Returns the recovery of a manifest that cannot be used.
fn manifest_recovery(error: &ManifestError) -> Recovery {
    match &error.problem {
        ManifestProblem::UnknownKey { key } => Recovery::hint(match key {
            Some(key) => format!(
                "remove or rename `{key}` in {}, because the manifest schema does not declare it",
                shown(&error.path)
            ),
            // A key that is not a plain name can be a secret, so the hint
            // names its line in place of the key.
            None => format!(
                "remove or rename the unknown key on the line that the error names in {}, because the manifest schema does not declare it",
                shown(&error.path)
            ),
        }),
        ManifestProblem::Newer { .. } => {
            Recovery::hint("upgrade mxv to a version that reads this manifest version")
        }
        ManifestProblem::Reserved { section } => Recovery::hint(format!(
            "remove the section `{section}` from {}, because this version of mxv does not run it",
            shown(&error.path)
        )),
        ManifestProblem::Unreadable { .. } => {
            Recovery::hint(format!("make {} readable", shown(&error.path)))
        }
        ManifestProblem::UnitName { name } => Recovery::hint(format!(
            "rename the unit {} in {} to 1 to 64 lowercase letters, digits, `-` and `_`, starting with a letter or a digit",
            multiverse::quoted(name),
            shown(&error.path)
        )),
        ManifestProblem::NameClash { name, other } => Recovery::hint(format!(
            "rename {} in {} or in {}, or give one of the checkouts another folder, whose name prefixes its names, with `--as`",
            multiverse::quoted(name),
            shown(&error.path),
            shown(other)
        )),
        ManifestProblem::ServiceClash { name, .. } => Recovery::hint(format!(
            "declare `{name}` the same way in every service of the workspace, or rename it in one of them, in {}",
            shown(&error.path)
        )),
        // The file's path is relative to the directory that the manifest's
        // paths start from, which is the workspace directory for the
        // workspace manifest of several checkouts, so the hint names that
        // directory and never the checkout.
        ManifestProblem::StarmapFile { unit, file, .. } => Recovery::hint(format!(
            "create the regular file {} below the directory that the paths of {} are relative to, or change or remove the `starmap` key of {} in that manifest",
            multiverse::quoted_path(file),
            shown(&error.path),
            multiverse::quoted(unit)
        )),
        _ if error.line.is_some() => Recovery::hint(format!(
            "fix the line of {} that the message names",
            shown(&error.path)
        )),
        ManifestProblem::Invalid { .. } | ManifestProblem::Unrunnable { .. } => Recovery::hint(
            format!("fix what the message names in {}", shown(&error.path)),
        ),
        _ => Recovery::hint(format!(
            "fix what the message names in {}",
            shown(&error.path)
        )),
    }
}

/// Returns the values at fault in a manifest that cannot be used.
fn manifest_fields(error: &ManifestError) -> Vec<Field<'_>> {
    let mut fields = vec![Field::new("path", shown(&error.path))];
    if let Some(line) = error.line {
        fields.push(Field::new("line", line));
    }
    match &error.problem {
        ManifestProblem::UnknownKey { key } => {
            fields.extend(key.as_ref().map(|key| Field::new("key", key)));
        }
        ManifestProblem::Reserved { section } => fields.push(Field::new("section", section)),
        ManifestProblem::Newer { version } => fields.push(Field::new("version", *version)),
        // A name or a file that a message would not quote is left out of
        // the fields too, because a consumer prints what they hold.
        ManifestProblem::UnitName { name } => {
            fields.extend(multiverse::is_quotable(name).then(|| Field::new("unit", name)));
        }
        ManifestProblem::Invalid { message }
        | ManifestProblem::Unreadable { message }
        | ManifestProblem::Unrunnable { message } => {
            fields.push(Field::new("message", message));
        }
        ManifestProblem::NameClash { name, other } => {
            fields.extend(multiverse::is_quotable(name).then(|| Field::new("name", name)));
            fields.push(Field::new("other", shown(other)));
        }
        ManifestProblem::ServiceClash { name, message } => {
            fields.push(Field::new("name", name));
            fields.push(Field::new("message", message));
        }
        ManifestProblem::StarmapFile { unit, file, found } => {
            fields.extend(multiverse::is_quotable(unit).then(|| Field::new("unit", unit)));
            fields.extend(
                multiverse::quoted_path(file)
                    .is_quotable()
                    .then(|| Field::new("file", file.display().to_string())),
            );
            fields.push(Field::new("found", found.as_str()));
        }
        _ => {}
    }
    fields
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
                volumes.join(", ")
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
                shown(workspace),
                shown(&checkout.join(MANIFEST_FILE))
            ),
            Self::Manifest(error) => error.fmt(formatter),
            Self::UnknownProcess { workspace, process } => write!(
                formatter,
                "the workspace {workspace} has no unit named {process}"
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
                (None, None) => write!(
                    formatter,
                    "a signal ended the unit {process} before it was ready"
                ),
            },
            Self::NotReady {
                process,
                waited,
                seconds,
                ..
            } => match &**waited {
                Waited::Log { pattern } => write!(
                    formatter,
                    "the unit {process} wrote no log line that matches {} within {seconds} seconds, so mxv stopped it",
                    multiverse::quoted(pattern)
                ),
                Waited::Port { port, number } => write!(
                    formatter,
                    "the unit {process} did not accept a connection on {port} (port {number}) within {seconds} seconds, so mxv stopped it"
                ),
                _ => write!(
                    formatter,
                    "the unit {process} was not ready within {seconds} seconds, so mxv stopped it"
                ),
            },
            Self::ForeignListener {
                process,
                port,
                number,
                pid: Some(pid),
                ..
            } => write!(
                formatter,
                "a connection to {port} (port {number}) succeeded, and the process {pid}, which is not part of {process}, listens on it, so mxv stopped {process}"
            ),
            Self::ForeignListener {
                process,
                port,
                number,
                pid: None,
                ..
            } => write!(
                formatter,
                "a connection to {port} (port {number}) succeeded, and no process of {process}'s group listens on it, so another program holds the port and mxv stopped {process}"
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
                "the manifest of the workspace {workspace} declares no port named {port}"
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
            Self::Secret { failure, .. } => fmt_secret(formatter, failure),
        }
    }
}

/// Returns the recovery of [`RunFailure::StillNeeded`]: the `mxv down` of
/// the workspace `workspace` that stops `unit` with the units `by` that
/// need it.
fn down_all(workspace: &str, unit: &str, by: &[String]) -> Recovery {
    Recovery::Run(
        by.iter()
            .map(String::as_str)
            .chain(std::iter::once(unit))
            .fold(
                Call::new(&["down"]).value("workspace", workspace),
                |call, name| call.value("processes", name),
            ),
    )
}

/// Writes the message of [`RunFailure::PermissionsNotGranted`].
fn fmt_not_granted(
    formatter: &mut fmt::Formatter<'_>,
    repository: &str,
    paths: &[PathBuf],
    asks: &[String],
    declined: bool,
) -> fmt::Result {
    let paths: Vec<String> = paths.iter().map(|path| shown(path)).collect();
    if declined {
        write!(
            formatter,
            "the answer was not yes, so mxv granted nothing to the repository {repository} ({}) and started, stopped and ran nothing",
            paths.join(", ")
        )
    } else {
        write!(
            formatter,
            "the repository {repository} ({}) asks for permissions that no person has granted, so mxv started, stopped and ran nothing: {}",
            paths.join(", "),
            asks.join("; ")
        )
    }
}

/// Returns the recovery of [`RunFailure::Secret`] for `failure` in the
/// workspace `workspace`. Only a person at a terminal can grant a
/// reference, because `up` asks there. A store that could not give the
/// value, when a `[secrets.*]` table is named after the variable, is signed
/// in to the way the person normally does, or as the repository's owner
/// says. The recovery names the table and never sends the reader to its
/// `sign_in`, which a repository can write as a command that prints a
/// secret and no person approved. A secret without a bind is saved in the login
/// Keychain with the `security` command that names its service and
/// account, which asks for the value.
fn secret_recovery(workspace: &str, failure: &SecretFailure) -> Recovery {
    let up = Call::new(&["up"])
        .value("workspace", workspace)
        .value("processes", &failure.unit);
    match (&failure.problem, &failure.sign_in_table) {
        (SecretProblem::NotGranted, _) => Recovery::Terminal(up),
        (SecretProblem::SetInManifest, _) => Recovery::after(
            format!(
                "remove {} from the env of the process {} in mxv.toml, so mxv reads it from {}",
                failure.variable,
                failure.unit,
                failure.source.store()
            ),
            Then::Run(up),
        ),
        (_, Some(table)) => Recovery::after(
            format!(
                "sign in to {}, the secret store of `[secrets.{table}]`, the way you normally do, or ask the repository's owner how",
                failure.source.store()
            ),
            Then::Run(up),
        ),
        (_, None) if failure.keychain.is_some() => {
            let save = failure
                .keychain
                .as_ref()
                .map(multiverse::KeychainItem::save_command)
                .unwrap_or_default();
            Recovery::after(
                format!(
                    "save the value of {} in the login Keychain with `{save}`, which asks for it, and allow mxv to read it if the Keychain asks",
                    failure.variable
                ),
                Then::Run(up),
            )
        }
        (_, None) => Recovery::after(
            format!(
                "make {} give the value of {}",
                failure.source.store(),
                failure.variable
            ),
            Then::Run(up),
        ),
    }
}

/// Returns the fields of [`RunFailure::Secret`]: the workspace, the unit,
/// the variable, its store and reference, the file that declares it, and
/// the name of the `[secrets.*]` table whose `sign_in` signs in to the
/// store when there is one, and the Keychain service and account of a
/// secret without a bind. None holds a value or a `sign_in`.
fn secret_fields<'a>(workspace: &'a str, failure: &'a SecretFailure) -> Vec<Field<'a>> {
    let mut fields = vec![
        Field::new("workspace", workspace),
        Field::new("unit", &failure.unit),
        Field::new("variable", &failure.variable),
        Field::new("store", failure.source.store()),
    ];
    if let Some(reference) = failure.source.reference() {
        fields.push(Field::new("reference", reference));
    }
    fields.push(Field::new("file", shown(&failure.file)));
    if let Some(table) = &failure.sign_in_table {
        fields.push(Field::new("sign_in_table", table));
    }
    if let Some(item) = &failure.keychain {
        fields.push(Field::new("keychain_service", &item.service));
        fields.push(Field::new("keychain_account", &item.account));
    }
    fields
}

/// Writes the message of [`RunFailure::Secret`].
fn fmt_secret(formatter: &mut fmt::Formatter<'_>, failure: &SecretFailure) -> fmt::Result {
    let SecretFailure {
        unit,
        variable,
        source,
        file,
        problem,
        ..
    } = failure;
    let from = match (source.reference(), &failure.keychain) {
        (Some(reference), _) => format!("{reference} in {}", source.store()),
        (None, Some(item)) => format!(
            "the login Keychain item of service {} and account {}",
            item.service, item.account
        ),
        (None, None) => format!("the Keychain item of {variable}"),
    };
    match problem {
        SecretProblem::NotGranted => write!(
            formatter,
            "no person granted the unit {unit} the secret {variable} from {from}, which {} names, so mxv did not start {unit}",
            shown(file)
        ),
        SecretProblem::Unavailable { reason } => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, which {} names, because {reason}, so mxv did not start {unit}",
            shown(file)
        ),
        SecretProblem::SetInManifest => write!(
            formatter,
            "the env of the unit {unit} in mxv.toml writes a value for {variable}, which {} declares a secret, so mxv did not start {unit}; remove {variable} from the env so mxv reads it from {from}",
            shown(file)
        ),
        _ => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, so mxv did not start {unit}"
        ),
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

impl RunFailure {
    /// Returns the failure of the workspace `workspace`, whose units ask
    /// for what `ask` names, which no person granted. `declined` says that
    /// a person at a terminal answered something other than yes.
    pub(crate) fn not_granted(
        workspace: &str,
        ask: &multiverse::PermissionAsk,
        declined: bool,
    ) -> Self {
        Self::PermissionsNotGranted {
            workspace: workspace.to_owned(),
            repository: ask.repository().to_owned(),
            paths: ask.paths().to_vec(),
            asks: ask.growth().sentences(),
            declined,
        }
    }

    /// Returns the fields of a failure that phase's running of the
    /// workspace's apps added.
    fn transition_fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::VolumeRenamed { workspace, volumes } => vec![
                Field::new("workspace", workspace),
                Field::new(
                    "volumes",
                    FieldValue::list(volumes.iter().map(|volume| &volume.volume)),
                ),
                Field::new(
                    "old_volumes",
                    FieldValue::list(volumes.iter().map(|volume| &volume.old)),
                ),
                Field::new(
                    "new_volumes",
                    FieldValue::list(volumes.iter().map(|volume| &volume.new)),
                ),
            ],
            Self::Unrunnable {
                kind,
                workspace,
                unit,
                message,
            } => unrunnable_fields(kind, workspace, unit.as_deref(), message),
            Self::BuildFailed {
                workspace,
                process,
                code,
                signal,
            } => {
                let mut fields = vec![
                    Field::new("workspace", workspace),
                    Field::new("process", process),
                ];
                if let Some(code) = code {
                    fields.push(Field::new("code", i64::from(*code)));
                }
                if let Some(signal) = signal {
                    fields.push(Field::new("signal", i64::from(*signal)));
                }
                fields
            }
            Self::BuildUnstartable {
                workspace,
                process,
                reason,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("reason", reason),
            ],
            Self::BuildTimedOut {
                workspace,
                process,
                seconds,
            } => vec![
                Field::new("workspace", workspace),
                Field::new("process", process),
                Field::new("seconds", *seconds),
            ],
            Self::NotCurrent
            | Self::ManifestMissing { .. }
            | Self::Manifest(_)
            | Self::UnknownProcess { .. }
            | Self::PortTaken { .. }
            | Self::UnknownPort { .. }
            | Self::Exited { .. }
            | Self::NotReady { .. }
            | Self::ForeignListener { .. }
            | Self::DetachedListener { .. }
            | Self::Unstoppable { .. }
            | Self::Running { .. }
            | Self::PermissionsNotGranted { .. }
            | Self::StillNeeded { .. }
            | Self::Secret { .. }
            | Self::Volumes { .. } => Vec::new(),
        }
    }

    /// Writes the message of a failure that phase's running of the
    /// workspace's apps added.
    fn fmt_transition(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VolumeRenamed { workspace, volumes } => write!(
                formatter,
                "adding a checkout to the workspace {workspace} prefixes the names of its containers' volumes, and these hold data under the old names: {}; the containers would start on empty volumes",
                volumes
                    .iter()
                    .map(|volume| format!(
                        "{} in {}, which becomes {}",
                        volume.volume, volume.old, volume.new
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Unrunnable { kind, message, .. }
                if matches!(
                    **kind,
                    UnrunnableKind::ProvidedUnknown(_)
                        | UnrunnableKind::ProvidedUnassigned(_)
                        | UnrunnableKind::StarmapInvalid { .. }
                        | UnrunnableKind::Check(_)
                ) =>
            {
                formatter.write_str(message)
            }
            Self::Unrunnable {
                unit: Some(unit),
                message,
                ..
            } => write!(formatter, "phase cannot run the unit {unit}: {message}"),
            Self::Unrunnable {
                unit: None,
                message,
                ..
            } => write!(formatter, "phase cannot run the manifest: {message}"),
            Self::BuildFailed {
                process,
                code,
                signal,
                ..
            } => match (code, signal) {
                (Some(code), _) => write!(
                    formatter,
                    "the build of {process} exited with status {code}, so mxv stopped and started nothing"
                ),
                (None, Some(signal)) => write!(
                    formatter,
                    "signal {signal} ended the build of {process}, so mxv stopped and started nothing"
                ),
                (None, None) => write!(
                    formatter,
                    "the build of {process} ended without a status, so mxv stopped and started nothing"
                ),
            },
            Self::BuildUnstartable {
                process, reason, ..
            } => write!(
                formatter,
                "the build of {process} could not start, so mxv stopped and started nothing: {reason}"
            ),
            Self::BuildTimedOut {
                process, seconds, ..
            } => write!(
                formatter,
                "the build of {process} was still running after {seconds} seconds, so mxv ended it and stopped and started nothing"
            ),
            Self::NotCurrent
            | Self::ManifestMissing { .. }
            | Self::Manifest(_)
            | Self::UnknownProcess { .. }
            | Self::PortTaken { .. }
            | Self::UnknownPort { .. }
            | Self::Exited { .. }
            | Self::NotReady { .. }
            | Self::ForeignListener { .. }
            | Self::DetachedListener { .. }
            | Self::Unstoppable { .. }
            | Self::Running { .. }
            | Self::PermissionsNotGranted { .. }
            | Self::StillNeeded { .. }
            | Self::Secret { .. }
            | Self::Volumes { .. } => Ok(()),
        }
    }
}

impl std::error::Error for RunFailure {}
