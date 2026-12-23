//! The `mxv self` commands, which read mxv's usage log through
//! crumbkit-usage at the paths that crumbkit fixes for them.

use clap::Subcommand;
use crumbkit_usage::{SelfFigures, SelfRuns, SelfRunsExport, SelfUsage};

/// The commands that review mxv itself.
#[derive(Debug, Subcommand)]
pub(crate) enum SelfCommand {
    /// Report the patterns in mxv's usage log where callers waste effort.
    Usage(SelfUsage),
    /// Work with the figures of each command in mxv's usage log.
    Figures {
        /// What to do with the figures.
        #[command(subcommand)]
        command: FiguresCommand,
    },
    /// Work with each run in mxv's usage log.
    Runs {
        /// What to do with the runs.
        #[command(subcommand)]
        command: RunsCommand,
    },
}

/// The commands for the figures in mxv's usage log.
#[derive(Debug, Subcommand)]
pub(crate) enum FiguresCommand {
    /// List the figures of each command in mxv's usage log.
    List(SelfFigures),
}

/// The commands for the runs in mxv's usage log.
#[derive(Debug, Subcommand)]
pub(crate) enum RunsCommand {
    /// List each run in mxv's usage log, grouped by session.
    List(SelfRuns),
    /// Print the records of mxv's usage log after a run, oldest first.
    Export(SelfRunsExport),
}
