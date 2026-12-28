//! The fields of a failure that the multiverse library reports.

use crumbkit::{Field, FieldValue};
use multiverse::Error;

use super::{origin, shown};

/// Returns the values at fault in a failure of a lock or a Keychain: the lock
/// file, or the Keychain service and why it refused.
fn lock_fields(error: &Error) -> Vec<Field<'_>> {
    if let Error::KeychainRefused { service, reason } = error {
        vec![Field::new("service", service), Field::new("reason", reason)]
    } else if let Error::Busy { path } | Error::GrantsBusy { path } = error {
        vec![Field::new("path", shown(path))]
    } else {
        Vec::new()
    }
}

/// Returns the values at fault in a docker command that failed: its
/// operation, the container when it names one, and docker's message.
fn docker_fields<'a>(
    operation: &'a str,
    container: Option<&'a str>,
    message: &'a str,
) -> Vec<Field<'a>> {
    let mut fields = vec![Field::new("operation", operation)];
    if let Some(container) = container {
        fields.push(Field::new("container", container));
    }
    fields.push(Field::new("message", message));
    fields
}

/// Returns the values at fault in a technical failure of the library.
pub(super) fn library_fields(error: &Error) -> Vec<Field<'_>> {
    match error {
        Error::RepositoryNotFound { path } => vec![Field::new("path", shown(path))],
        Error::NoOrigin { repository }
        | Error::OriginRefused { repository, .. }
        | Error::EmptyOrigin { repository }
        | Error::NoDefaultBranch { repository } => {
            vec![Field::new("repository", shown(repository))]
        }
        Error::CommandFailed {
            operation,
            dir,
            message,
            ..
        } => vec![
            Field::new("operation", *operation),
            Field::new("dir", shown(dir)),
            Field::new("message", message),
        ],
        Error::TimedOut {
            operation,
            dir,
            deadline,
        } => vec![
            Field::new("operation", *operation),
            Field::new("dir", shown(dir)),
            Field::new("seconds", deadline.as_secs()),
        ],
        Error::Inaccessible { path, .. } => vec![Field::new("path", shown(path))],
        Error::MismatchedRecord { path, name } => {
            vec![Field::new("path", shown(path)), Field::new("name", name)]
        }
        Error::StateUnreadable { path, .. }
        | Error::CorruptRecord { path, .. }
        | Error::Unwritable { path, .. } => vec![Field::new("path", shown(path))],
        Error::Busy { .. } | Error::GrantsBusy { .. } => lock_fields(error),
        Error::KeychainRefused { .. } => lock_fields(error),
        Error::StateChanged { name } | Error::ArchiveUnfinished { name, .. } => {
            vec![Field::new("name", name.as_str())]
        }
        Error::TransitionRefused { name, from, to } => vec![
            Field::new("name", name.as_str()),
            Field::new("from", from.to_string()),
            Field::new("to", to.to_string()),
        ],
        Error::MismatchedCheckout { name, folder } => vec![
            Field::new("name", name.as_str()),
            Field::new("folder", folder),
        ],
        Error::WrongLock { locked, acted_on } => vec![
            Field::new("locked", locked.as_str()),
            Field::new("acted_on", acted_on.as_str()),
        ],
        Error::HostMismatch {
            workspaces,
            archives,
        } => vec![
            Field::new("workspaces", workspaces.as_str()),
            Field::new("archives", archives.as_str()),
        ],
        Error::OtherHost { workspace, owner } => vec![
            Field::new("name", workspace.as_str()),
            Field::new("owner", owner.as_str()),
        ],
        Error::DatedNamesTaken { name, last } => {
            vec![Field::new("name", name.as_str()), Field::new("last", last)]
        }
        Error::StoppedRestoreHoldsOtherFiles { name, path, found } => vec![
            Field::new("name", name.as_str()),
            Field::new("path", shown(path)),
            Field::new("paths", FieldValue::list(found.entries())),
        ],
        Error::MirrorBusy { mirror } => vec![Field::new("mirror", shown(mirror))],
        Error::TemplateInvalid { path, message } => vec![
            Field::new("path", shown(path)),
            Field::new("message", message),
        ],
        Error::ManifestUntrusted { path, reason } => vec![
            Field::new("path", shown(path)),
            Field::new("reason", reason),
        ],
        Error::TemplateAmbiguous { origin, templates } => vec![
            Field::new("origin", origin),
            Field::new(
                "templates",
                FieldValue::list(templates.iter().map(|path| shown(path))),
            ),
        ],
        Error::OriginNoBranch { origin, mirror } => origin::origin_fields(origin, mirror),
        Error::AddressUnknown { origin } => vec![Field::new("origin", origin)],
        Error::MirrorFetchFailed {
            origin,
            mirror,
            message,
            ..
        } => vec![
            Field::new("origin", origin.to_string()),
            Field::new("mirror", shown(mirror)),
            Field::new("message", message),
        ],
        Error::SshRefused {
            remote,
            login,
            message,
            ..
        } => vec![
            Field::new("remote", remote.to_string()),
            Field::new("host", error.ssh_host().unwrap_or(login)),
            Field::new("message", message),
        ],
        Error::NewerRecord { path, version } => vec![
            Field::new("path", shown(path)),
            Field::new("version", *version),
        ],
        Error::ProcessUnstartable { process, .. } => vec![Field::new("process", process)],
        Error::DockerUnavailable { message, .. }
        | Error::DockerComposeMissing { message, .. }
        | Error::DockerNoAddressPool { message, .. } => {
            vec![Field::new("message", message)]
        }
        Error::DockerFailed {
            operation,
            container,
            message,
            ..
        } => docker_fields(operation, container.as_deref(), message),
        Error::DockerForeign { kind, name } => {
            vec![Field::new("kind", *kind), Field::new("name", name)]
        }
        Error::Phase { code, message } => vec![
            Field::new("phase_code", *code),
            Field::new("message", message),
        ],
        Error::ProgramMissing { .. }
        | Error::RecordMissing { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. }
        | Error::ProcessTable { .. }
        | Error::UnsupportedOs { .. }
        | Error::NoFreePort { .. }
        | Error::DockerMissing { .. }
        | _ => Vec::new(),
    }
}
