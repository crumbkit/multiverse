//! The listing of `mxv status`.

use std::panic;
use std::thread::{self, ScopedJoinHandle};

use crumbkit::Listing;
use multiverse::{Checkout, Git};

use super::manifest::manifest_or_error;
use super::{StatusArgs, StatusRow, context};
use crate::endpoints;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next;
use crate::rows::{CheckoutStateRow, StatusSummary};
use crate::run_failures::RunFailure;

/// How many checkouts one command reads at the same time. Each one runs one
/// git command at a time, so this is also the most git commands at once. The
/// `git status` of a checkout with a submodule starts another git process in
/// the submodule. A workspace with more checkouts reads the rest once these
/// are read.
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
    let checkouts = read_together(&context.workspace.checkouts);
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

/// Returns the state of each of `checkouts`, in their order. Up to
/// [`MOST_AT_ONCE`] of them are read at the same time, each in a thread of
/// its own. A checkout whose thread the machine refuses to start is read in
/// this one.
fn read_together(checkouts: &[Checkout]) -> Vec<CheckoutStateRow> {
    let mut rows = Vec::with_capacity(checkouts.len());
    for group in checkouts.chunks(MOST_AT_ONCE) {
        thread::scope(|scope| {
            let readers: Vec<_> = group
                .iter()
                .map(|checkout| {
                    let read = move || CheckoutStateRow::read(&Git, checkout);
                    thread::Builder::new()
                        .spawn_scoped(scope, read)
                        .map_err(|_| read)
                })
                .collect();
            for reader in readers {
                rows.push(match reader.map(ScopedJoinHandle::join) {
                    Ok(Ok(row)) => row,
                    Ok(Err(panicked)) => panic::resume_unwind(panicked),
                    Err(read) => read(),
                });
            }
        });
    }
    rows
}
