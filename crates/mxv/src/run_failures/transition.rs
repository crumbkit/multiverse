//! The message and the fields of the failures that stop a command before it
//! starts a unit: a plan that phase cannot run, a build that did not pass,
//! and volumes that `mxv add` would rename.

use std::fmt;

use crumbkit::{Field, FieldValue};
use multiverse::{UnrunnableKind, in_quotes, printable};

use super::RunFailure;
use super::fields::unrunnable_fields;

impl RunFailure {
    /// Returns the fields of a failure that phase's running of the
    /// workspace's apps added.
    pub(super) fn transition_fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::VolumeRenamed {
                workspace, volumes, ..
            } => vec![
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
                ..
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
            | Self::Manifest { .. }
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
    pub(super) fn fmt_transition(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VolumeRenamed {
                workspace, volumes, ..
            } => write!(
                formatter,
                "adding a checkout to the workspace {workspace} prefixes the names of its containers' volumes, and these hold data under the old names: {}; the containers would start on empty volumes",
                volumes
                    .iter()
                    .map(|volume| format!(
                        "{} in {}, which becomes {}",
                        in_quotes(&volume.volume),
                        in_quotes(&volume.old),
                        in_quotes(&volume.new)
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
            Self::Unrunnable { unit, message, .. } => {
                let unit = unit.as_deref().map(in_quotes);
                let place =
                    unit.map_or_else(|| "manifest".to_owned(), |unit| format!("unit {unit}"));
                write!(formatter, "phase cannot run the {place}: {message}")
            }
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
                "the build of {process} could not start, so mxv stopped and started nothing: {}",
                printable(reason)
            ),
            Self::BuildTimedOut {
                process, seconds, ..
            } => write!(
                formatter,
                "the build of {process} was still running after {seconds} seconds, so mxv ended it and stopped and started nothing"
            ),
            Self::NotCurrent
            | Self::ManifestMissing { .. }
            | Self::Manifest { .. }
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
