//! Whether `mxv archive` of a workspace would run as it is, and what it would
//! delete, for the refusal of a removal that offers it.

use multiverse::{ArchivePlanned, Mode, WorkspaceName};

use super::asking::must_ask;
use super::options::options;
use super::outsider::outside_reason;
use super::{ArchiveArgs, archives};
use crate::environment::Environment;
use crate::processes;
use crate::verbs::configured;

/// Returns the declared browser-test output that `mxv archive --workspace NAME`
/// of the workspace `name` would delete now without a question, each directory
/// with its checkout's name in front. It is `None` when the archive would
/// refuse or ask, and when mxv cannot tell, so that a refusal offers only an
/// archive that runs. It changes nothing and takes no lock.
pub(crate) fn unasked_deletes(
    environment: &Environment,
    name: &WorkspaceName,
) -> Option<Vec<String>> {
    planned(environment, name).ok().flatten()
}

/// Returns what [`unasked_deletes`] returns, or why mxv cannot tell.
fn planned(
    environment: &Environment,
    name: &WorkspaceName,
) -> Result<Option<Vec<String>>, crumbkit::Error> {
    let args = ArchiveArgs {
        delete_volumes: false,
        unattended: false,
        ..ArchiveArgs::unattended(name.as_str())
    };
    let options = options(environment, name, &args)?;
    let planned = configured(environment)?
        .plan_archive(&archives(environment)?, name, options, Mode::DryRun)
        .map_err(crate::failures::MxvFailure::from)?;
    let ArchivePlanned::Ready(plan) = planned else {
        return Ok(None);
    };
    let workspace = &plan.removal.workspace;
    let running = processes::running(environment, workspace)?;
    let outside = outside_reason(workspace).map_err(crate::failures::MxvFailure::from)?;
    let runs = outside.is_none() && !must_ask(&plan, &running, &[]);
    // An archive that asks nothing deletes no other path that only a manifest
    // declares.
    Ok(runs.then_some(plan.removal.manifest))
}
