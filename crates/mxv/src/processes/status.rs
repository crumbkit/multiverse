//! The listing of `mxv status`.

use std::process::ExitCode;

use crumbkit::{Listing, Run};
use multiverse::{Git, ProcessStatus};

use super::manifest::manifest_or_error;
use super::{Context, STATUS, STATUS_TEXT, StatusArgs, context};
use crate::endpoints;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next::{self, Next};
use crate::rows::{CheckoutStateRow, ProcessRow, StatusSummary, UnitRow};
use crate::run_failures::RunFailure;
use crate::together::together;

/// How many checkouts one command reads at the same time. Each one runs one
/// git command at a time, so this is also the most git commands at once. The
/// `git status` of a checkout with a submodule starts another git process in
/// the submodule. A workspace with more checkouts reads each further one once
/// one of these is read.
const MOST_AT_ONCE: usize = 8;

/// What `mxv status` reads.
struct Read {
    /// The workspace.
    context: Context,
    /// The state of each unit.
    statuses: Vec<ProcessStatus>,
    /// What stands above the rows.
    summary: StatusSummary,
    /// The next steps that [`next::of_workspace`] gives.
    steps: Vec<Next>,
}

/// Prints each process of the workspace that `args` names and its state, and
/// returns the exit code. `text` says that no flag chooses another view than
/// the default text.
pub(crate) fn finish_status(
    output: Run,
    environment: &Environment,
    args: &StatusArgs,
    text: bool,
) -> ExitCode {
    let read = read(environment, args);
    if text && !output.is_json() {
        return crumbkit::finish(output, STATUS_TEXT, read.map(|read| read.text(environment)));
    }
    let listing = read.map(|read| {
        let rows = endpoints::rows(environment, &read.context.workspace, &read.statuses);
        next::with(
            Listing::from_all(rows, None).summary(read.summary),
            read.steps,
        )
    });
    crumbkit::finish(output, STATUS, listing)
}

/// Reads the workspace that `args` names, its units and its checkouts.
fn read(environment: &Environment, args: &StatusArgs) -> Result<Read, crumbkit::Error> {
    let context = context(environment, args.named(), &[])?;
    let (manifest, error) = manifest_or_error(&context.workspace);
    let statuses = context
        .runs
        .status(&context.workspace, manifest.as_ref())
        .map_err(MxvFailure::from)?;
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
    Ok(Read {
        context,
        statuses,
        summary,
        steps,
    })
}

impl Read {
    /// Returns the default text: each unit with its state and address, below
    /// the short summary, and the steps with one that reads the log of each
    /// unit that ended with a problem.
    fn text(self, environment: &Environment) -> Listing<UnitRow, String> {
        let workspace = &self.context.workspace;
        let addresses =
            endpoints::addresses(environment, &self.context.store, workspace, &self.statuses);
        let rows: Vec<UnitRow> = self
            .statuses
            .iter()
            .map(|status| UnitRow::new(&ProcessRow::from(status), addresses.of(&status.name)))
            .collect();
        let mut steps = self.steps;
        steps.extend(
            rows.iter()
                .filter_map(UnitRow::problem_name)
                .map(|unit| next::of_ended(workspace.name.as_str(), unit)),
        );
        next::with(
            Listing::from_all(rows, None).summary(self.summary.brief()),
            steps,
        )
    }
}
