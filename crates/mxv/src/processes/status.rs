//! The listing of `mxv status`.

use crumbkit::Listing;
use multiverse::Git;

use super::manifest::manifest_or_error;
use super::{StatusArgs, StatusRow, context};
use crate::endpoints;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next;
use crate::rows::{CheckoutStateRow, StatusSummary};
use crate::run_failures::RunFailure;

/// Returns each process of the workspace that `args` names and its state,
/// with the next steps that [`next::of_workspace`] gives.
pub(crate) fn status(
    environment: &Environment,
    args: &StatusArgs,
) -> Result<Listing<StatusRow, StatusSummary>, crumbkit::Error> {
    let context = context(environment, args.workspace.as_ref(), &[])?;
    let (manifest, error) = manifest_or_error(&context.workspace);
    let statuses = context
        .runs
        .status(&context.workspace, manifest.as_ref())
        .map_err(MxvFailure::from)?;
    let rows = endpoints::rows(environment, &context.workspace, &statuses);
    let checkouts = context
        .workspace
        .checkouts
        .iter()
        .map(|checkout| CheckoutStateRow::read(&Git, checkout))
        .collect();
    let summary = StatusSummary::new(
        &context.workspace,
        manifest.as_ref(),
        error.map(RunFailure::manifest).as_ref(),
        checkouts,
    );
    let steps = next::of_workspace(environment, &context.workspace, manifest.is_some());
    let listing = Listing::from_all(rows, None).summary(summary);
    Ok(next::with(listing, steps))
}
