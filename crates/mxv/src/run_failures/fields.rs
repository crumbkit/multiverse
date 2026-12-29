//! What each failure of a process verb puts in its document: its code, its
//! causes, its next steps and its fields.

use crumbkit::{Code, Failure, Field, FieldValue, Recovery};
use multiverse::{
    MANIFEST_FILE, ManifestProblem, ProvidedBind, SecretProblem, UnrunnableKind, Waited,
};

use super::binds::{check_failure, refused_bind, unit_port};
use super::manifest::manifest_fields;
use super::recovery::steps;
use super::secrets::secret_fields;
use super::unrunnable::{unrunnable_causes, unrunnable_code};
use super::{
    BUILD_FAILED, BUILD_TIMED_OUT, BUILD_UNSTARTABLE, MANIFEST_INVALID, MANIFEST_NAME_CLASH,
    MANIFEST_NEWER, MANIFEST_NO_CHECKOUT, MANIFEST_NOT_FOUND, MANIFEST_RESERVED,
    MANIFEST_STARMAP_FILE, MANIFEST_UNIT_NAME, MANIFEST_UNKNOWN_KEY, MANIFEST_UNREADABLE,
    MANIFEST_UNRUNNABLE, PERMISSIONS_NOT_GRANTED, PORT_NOT_FOUND, PORT_TAKEN,
    PROCESS_DETACHED_LISTENER, PROCESS_EXITED, PROCESS_FOREIGN_LISTENER, PROCESS_NOT_FOUND,
    PROCESS_NOT_READY, PROCESS_STILL_NEEDED, PROCESS_UNSTOPPABLE, RunFailure, SECRET_NOT_GRANTED,
    SECRET_SET_IN_MANIFEST, SECRET_UNAVAILABLE, VOLUME_RENAMED, WORKSPACE_NOT_CURRENT,
    WORKSPACE_RUNNING, WORKSPACE_VOLUMES,
};
use crate::failures::shown;

impl Failure for RunFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::NotCurrent => WORKSPACE_NOT_CURRENT,
            Self::Running { .. } => WORKSPACE_RUNNING,
            Self::Volumes { .. } => WORKSPACE_VOLUMES,
            Self::VolumeRenamed { .. } => VOLUME_RENAMED,
            Self::Unrunnable { kind, .. } => unrunnable_code(kind),
            Self::ManifestMissing { .. } => MANIFEST_NOT_FOUND,
            Self::Manifest { error, .. } => match error.problem {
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
                ManifestProblem::NoCheckout { .. } => MANIFEST_NO_CHECKOUT,
                // The library marks the problem non-exhaustive, so a
                // problem that a later version adds reads as invalid until
                // mxv gives it a code of its own.
                ManifestProblem::Invalid { .. }
                | ManifestProblem::PostgresNameTooLong { .. }
                | ManifestProblem::MysqlDatabase { .. } => MANIFEST_INVALID,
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
            Self::Secret { failure, .. } => match failure.failure.problem {
                SecretProblem::NotGranted => SECRET_NOT_GRANTED,
                SecretProblem::SetInManifest => SECRET_SET_IN_MANIFEST,
                // The library marks the problem non-exhaustive, so a
                // problem that a later version adds reads as unavailable.
                SecretProblem::Unavailable { .. } | _ => SECRET_UNAVAILABLE,
            },
        }
    }

    fn alternatives(&self) -> Vec<Recovery> {
        steps(self).alternatives
    }

    fn causes(&self) -> Vec<String> {
        if let Self::Unrunnable { kind, .. } = self {
            unrunnable_causes(kind)
        } else {
            Vec::new()
        }
    }

    fn recovery(&self) -> Recovery {
        steps(self).recovery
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
            Self::Manifest { error, .. } => manifest_fields(error),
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
                ..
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
                ..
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
                    // A oneshot waits for its exit, which has no port.
                    Waited::Exit => {}
                    Waited::Service | _ => {}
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
                ..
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
                asking,
                lacking,
                declined,
                ..
            } => {
                let names: Vec<&str> = asking.iter().map(|asking| asking.name.as_str()).collect();
                let paths = asking.iter().flat_map(|asking| &asking.paths);
                let mut fields = vec![
                    Field::new("workspace", workspace),
                    Field::new("repository", names.join("+")),
                    Field::new("paths", FieldValue::list(paths.map(|path| shown(path)))),
                    Field::new("asks", FieldValue::list(lacking.asks.iter())),
                    Field::new("declined", *declined),
                ];
                if !lacking.secrets.is_empty() {
                    fields.push(Field::new(
                        "secrets",
                        FieldValue::list(lacking.secrets.iter()),
                    ));
                }
                fields
            }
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
            | Self::Manifest { .. }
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

/// Returns the fields of a plan of `workspace` that phase cannot run, by
/// its `kind`: the variable, unit and port of the first bind that names no
/// port with every such bind under `binds`, the file of a starmap file that
/// does not parse, and otherwise the workspace, the unit and the message.
pub(super) fn unrunnable_fields<'a>(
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
    } else if let UnrunnableKind::TaskSecret { variable, .. } = kind {
        vec![
            Field::new("workspace", workspace),
            Field::new("variable", variable),
            Field::new("message", message),
        ]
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
