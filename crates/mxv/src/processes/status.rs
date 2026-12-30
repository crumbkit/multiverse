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
use crate::together::together;

/// How many checkouts one command reads at the same time. Each one runs one
/// git command at a time, so this is also the most git commands at once. The
/// `git status` of a checkout with a submodule starts another git process in
/// the submodule. A workspace with more checkouts reads each further one once
/// one of these is read.
const MOST_AT_ONCE: usize = 8;

/// Returns each process of the workspace that `args` names and its state,
/// with the next steps that [`next::of_workspace`] gives.
pub(crate) fn status(
    environment: &Environment,
    args: &StatusArgs,
) -> Result<Listing<StatusRow, StatusSummary>, crumbkit::Error> {
    let context = context(environment, args.named(), &[])?;
    let (manifest, error) = manifest_or_error(&context.workspace);
    let statuses = context
        .runs
        .status(&context.workspace, manifest.as_ref())
        .map_err(MxvFailure::from)?;
    let rows = endpoints::rows(environment, &context.workspace, &statuses);
    let checkouts = together(
        context.workspace.checkouts.iter().collect(),
        MOST_AT_ONCE,
        |checkout| CheckoutStateRow::read(&Git, checkout),
    );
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
