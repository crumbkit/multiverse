//! Whether `mxv archive` of a workspace would run as it is, for the refusal of
//! a removal that offers it.

use multiverse::{ArchivePlanned, Mode, WorkspaceName};

use super::asking::must_ask;
use super::options::options;
use super::outsider::outside_reason;
use super::{ArchiveArgs, archives};
use crate::environment::Environment;
use crate::processes;
use crate::verbs::configured;

/// Reports whether `mxv archive --workspace NAME` of the workspace `name` would
/// archive it now without a question. It is false when the archive would
/// refuse or ask, and when mxv cannot tell, so that a refusal offers only an
/// archive that runs. It changes nothing and takes no lock.
pub(crate) fn runs_unasked(environment: &Environment, name: &WorkspaceName) -> bool {
    planned(environment, name).unwrap_or(false)
}

/// Returns what [`runs_unasked`] returns, or why mxv cannot tell.
fn planned(environment: &Environment, name: &WorkspaceName) -> Result<bool, crumbkit::Error> {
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
        return Ok(false);
    };
    let workspace = &plan.removal.workspace;
    let running = processes::running(environment, workspace)?;
    let outside = outside_reason(workspace).map_err(crate::failures::MxvFailure::from)?;
    Ok(outside.is_none() && !must_ask(&plan, &running, &[]))
}
