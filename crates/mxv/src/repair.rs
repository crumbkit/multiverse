//! The verb `repair`, which lists and sweeps state that no record names
//! (`mxv repair --orphans`). The `orphans` module runs the sweep and the
//! `result` module holds the document that it prints.

use clap::Args;
use crumbkit::{Document, DryRun, Prose, Run, Yes};

use crate::environment::Environment;

mod orphans;
mod result;
#[cfg(test)]
mod tests;

use self::orphans::orphans;
use self::result::RepairResult;

/// The document that `mxv repair` prints.
pub(crate) const REPAIR: Document<Prose<RepairResult>> = Document::new(
    "mxv",
    "repair",
    3,
    "What the sweep of what no record names did, or would do on a dry run.",
);

/// The arguments of `mxv repair`.
#[derive(Debug, Args)]
pub(crate) struct RepairArgs {
    /// List what no record names and delete its run files, run records and service data. phase's sweep first stops the processes that a run record names.
    #[arg(long, required = true)]
    pub(crate) orphans: bool,

    /// With --orphans, delete legacy archives that an earlier version of mxv moved aside, which hold the only copies of their files.
    #[arg(long, requires = "orphans")]
    pub(crate) delete_aside: bool,

    /// Print what the command would do, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Delete what --orphans lists without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

/// Lists and sweeps what no record names.
pub(crate) fn repair(
    output: &mut Run,
    environment: &Environment,
    args: &RepairArgs,
) -> Result<Prose<RepairResult>, crumbkit::Error> {
    orphans(output, environment, args)
}
