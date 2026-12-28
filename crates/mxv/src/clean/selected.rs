//! The workspaces that a run of `mxv clean` considers, by the names that the
//! caller gave.

use multiverse::{Error, Git, Workspace, Workspaces};

use crate::failures::MxvFailure;
use crate::verbs::parse_name;

/// A workspace that `clean` selected, by its key, or the failure to find or
/// read it.
pub(super) type Selected = (String, Result<Workspace, MxvFailure>);

/// Returns the key of each workspace that `names` selects, with the
/// workspace or the failure to find or read it: the named ones, in the
/// order given, or every workspace and every record that mxv cannot read.
pub(super) fn selected(
    workspaces: &Workspaces<Git>,
    names: &[String],
) -> Result<Vec<Selected>, MxvFailure> {
    if names.is_empty() {
        let records = workspaces.list()?;
        let mut found: Vec<Selected> = records
            .workspaces
            .into_iter()
            .map(|workspace| (workspace.name.to_string(), Ok(workspace)))
            .collect();
        found.extend(records.problems.into_iter().map(|problem| {
            let key = record_name(&problem);
            (key, Err(MxvFailure::from(problem)))
        }));
        return Ok(found);
    }
    Ok(names
        .iter()
        .map(|text| {
            let found = parse_name(text).and_then(|name| {
                workspaces.find(&name)?.ok_or(MxvFailure::NotFound {
                    name: name.to_string(),
                })
            });
            (text.clone(), found)
        })
        .collect())
}

/// Returns the name of the record that `problem` names, without `.json`.
pub(crate) fn record_name(problem: &Error) -> String {
    match problem {
        Error::CorruptRecord { path, .. }
        | Error::NewerRecord { path, .. }
        | Error::MismatchedRecord { path, .. }
        | Error::StateUnreadable { path, .. } => path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Error::RepositoryNotFound { .. }
        | Error::NoOrigin { .. }
        | Error::OriginRefused { .. }
        | Error::EmptyOrigin { .. }
        | Error::NoDefaultBranch { .. }
        | Error::OriginNoBranch { .. }
        | Error::AddressUnknown { .. }
        | Error::ProgramMissing { .. }
        | Error::CommandFailed { .. }
        | Error::TimedOut { .. }
        | Error::Unwritable { .. }
        | Error::Inaccessible { .. }
        | Error::RecordMissing { .. }
        | Error::StateChanged { .. }
        | Error::TransitionRefused { .. }
        | Error::MismatchedCheckout { .. }
        | Error::WrongLock { .. }
        | Error::HostMismatch { .. }
        | Error::OtherHost { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. }
        | Error::ArchiveUnfinished { .. }
        | Error::ProcessUnstartable { .. }
        | Error::ProcessTable { .. }
        | Error::UnsupportedOs { .. }
        | Error::Busy { .. }
        | Error::GrantsBusy { .. }
        | Error::DatedNamesTaken { .. }
        | Error::StoppedRestoreHoldsOtherFiles { .. }
        | Error::MirrorBusy { .. }
        | Error::MirrorFetchFailed { .. }
        | Error::SshRefused { .. }
        | Error::TemplateInvalid { .. }
        | Error::TemplateAmbiguous { .. }
        | Error::ManifestUntrusted { .. }
        | Error::NoFreePort { .. }
        | Error::DockerMissing { .. }
        | Error::DockerComposeMissing { .. }
        | Error::DockerNoAddressPool { .. }
        | Error::DockerUnavailable { .. }
        | Error::DockerFailed { .. }
        | Error::DockerForeign { .. }
        | Error::KeychainRefused { .. }
        | Error::Phase { .. } => String::new(),
        _ => String::new(),
    }
}
