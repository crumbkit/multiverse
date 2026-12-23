//! The code and the recovery of a plan that phase cannot run, by its kind.

use crumbkit::{Code, Recovery};
use multiverse::host_binary::BinaryRefusalCode;
use multiverse::{BindTarget, UnrunnableKind};

use super::binds_recovery;
use crate::{
    MANIFEST_PROVIDED_UNKNOWN, MANIFEST_STARMAP_INVALID, MANIFEST_UNRUNNABLE,
    MYSQL_DATA_UNREADABLE, MYSQL_SOCKET_PATH, PLAN_CHECK, POSTGRES_CLUSTER_UNREADABLE,
    POSTGRES_CLUSTER_VERSION, SERVICE_BINARY_MISSING, SERVICE_BINARY_TOO_OLD,
    SERVICE_BINARY_WRONG_SERVER,
};

/// Returns the code of a plan that phase cannot run, by its `kind`.
pub(super) fn unrunnable_code(kind: &UnrunnableKind) -> Code<'static> {
    match kind {
        UnrunnableKind::ProvidedUnknown(_) => MANIFEST_PROVIDED_UNKNOWN,
        UnrunnableKind::StarmapInvalid { .. } => MANIFEST_STARMAP_INVALID,
        UnrunnableKind::ProvidedUnassigned(_) => MANIFEST_UNRUNNABLE,
        UnrunnableKind::Check(_) => PLAN_CHECK,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::Missing,
            ..
        } => SERVICE_BINARY_MISSING,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::WrongServer,
            ..
        } => SERVICE_BINARY_WRONG_SERVER,
        UnrunnableKind::HostBinary { .. } => SERVICE_BINARY_TOO_OLD,
        UnrunnableKind::ClusterVersion => POSTGRES_CLUSTER_VERSION,
        UnrunnableKind::ClusterUnreadable => POSTGRES_CLUSTER_UNREADABLE,
        UnrunnableKind::MysqlSocketPath => MYSQL_SOCKET_PATH,
        UnrunnableKind::MysqlDataUnreadable => MYSQL_DATA_UNREADABLE,
        // The library marks the kind non-exhaustive, so a kind that a
        // later version adds reads as unrunnable until mxv gives it a code
        // of its own.
        UnrunnableKind::Plan => MANIFEST_UNRUNNABLE,
        _ => MANIFEST_UNRUNNABLE,
    }
}

/// Returns the recovery of a plan of `workspace` that phase cannot run, by
/// its `kind`. A refusal of binds whose needs name repositories that the
/// workspace has no checkout of adds each repository with `mxv add`.
pub(super) fn unrunnable_recovery(kind: &UnrunnableKind, workspace: &str) -> Recovery {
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
                        missing.map(|repo| repo.origin.to_string()),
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
        UnrunnableKind::ClusterUnreadable => Recovery::hint(format!(
            "make the cluster's PG_VERSION that the message names readable by this user and run `mxv up -w {workspace}` again, or run `mxv down -w {workspace}`, delete the cluster's directory that the message names, which loses its data, and run `mxv up -w {workspace}`, which makes an empty cluster"
        )),
        UnrunnableKind::MysqlSocketPath => Recovery::hint(
            "make the workspace again with `mxv new` while XDG_DATA_HOME names a directory with a shorter path",
        ),
        UnrunnableKind::MysqlDataUnreadable => Recovery::hint(format!(
            "make the directory that the message names readable by this user and run `mxv up -w {workspace}` again, or run `mxv down -w {workspace}`, delete that directory, which loses the workspace's MySQL data, and run `mxv up -w {workspace}`, which makes an empty one"
        )),
        UnrunnableKind::Plan => Recovery::hint("fix what the message names in the manifest"),
        _ => Recovery::hint("fix what the message names in the manifest"),
    }
}

/// Returns the causes of a plan that phase cannot run, by its `kind`: the
/// sentence of each bind that names no port, or of each failed check, when
/// there are several, and none otherwise, because the message already
/// says the one.
pub(super) fn unrunnable_causes(kind: &UnrunnableKind) -> Vec<String> {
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
        | UnrunnableKind::ClusterUnreadable
        | UnrunnableKind::MysqlSocketPath
        | UnrunnableKind::MysqlDataUnreadable
        | UnrunnableKind::Plan => Vec::new(),
        _ => Vec::new(),
    }
}
