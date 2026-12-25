//! The arguments, the rows and the summary of `mxv reclaim`.

use std::fmt;
use std::time::Duration;

use clap::Args;
use crumbkit::{Age, DryRun, Row};
use multiverse::in_quotes;
use schemars::JsonSchema;
use serde::Serialize;

use crate::units::{Size, parse_age, parse_size};

/// The shortest idle age that `--idle` accepts: ten minutes. A shorter
/// one would stop a workspace that a person left for a few minutes. The
/// config file's `stop_idle` and `clean_idle` may set a shorter age, for
/// tests.
pub(crate) const MIN_IDLE: Duration = Duration::from_secs(10 * 60);

/// Returns the idle age that `text` names for `--idle`, which is at least
/// [`MIN_IDLE`].
///
/// # Errors
///
/// Returns the reason that `text` is not an age or is shorter than
/// [`MIN_IDLE`].
pub(crate) fn parse_idle(text: &str) -> Result<Duration, String> {
    let age = parse_age(text)?;
    if age < MIN_IDLE {
        return Err(format!(
            "{text} is shorter than 10m, the shortest idle age that --idle accepts; stop_idle and clean_idle in the config file can set a shorter one",
            text = in_quotes(&text)
        ));
    }
    Ok(age)
}

/// The arguments of `mxv reclaim`.
#[derive(Debug, Args)]
pub(crate) struct ReclaimArgs {
    /// What to free: memory=SIZE or disk=SIZE, such as memory=2GiB
    #[arg(long, value_name = "NEED", value_parser = parse_need)]
    pub(crate) need: Need,

    /// How long a workspace must go unused to count as idle, at least 10m, such as 2h; it defaults to the config file's stop_idle, or else 2h, for memory, and to clean_idle, or else 7d, for disk
    #[arg(long, value_name = "AGE", value_parser = parse_idle)]
    pub(crate) idle: Option<std::time::Duration>,

    /// With a disk need, also delete the paths that only mxv.toml declares disposable
    ///
    /// Without it, reclaim keeps each path that only a repository's own mxv.toml declares disposable, because no person confirmed it. A memory need deletes nothing, so it ignores this flag.
    #[arg(long)]
    pub(crate) disposable: bool,

    /// Print what the command would stop or delete, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,
}

/// What a reclaim must free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    /// Bytes of resident memory, which stopping idle workspaces frees.
    Memory(u64),
    /// Bytes on disk, which cleaning idle workspaces' build output frees.
    Disk(u64),
}

/// Returns the need that `text` names: `memory=<SIZE>` or `disk=<SIZE>`,
/// with a size as `mxv clean` reads one, such as `memory=2GiB`.
///
/// # Errors
///
/// Returns the reason that `text` is not a need.
pub(crate) fn parse_need(text: &str) -> Result<Need, String> {
    let shape = || {
        format!(
            "{text} is not a need, which is memory=<SIZE> or disk=<SIZE>, such as memory=2GiB",
            text = in_quotes(&text)
        )
    };
    let (resource, size) = text.split_once('=').ok_or_else(shape)?;
    let resource = match resource.trim() {
        "memory" => Need::Memory,
        "disk" => Need::Disk,
        _ => return Err(shape()),
    };
    Ok(resource(parse_size(size)?))
}

/// What `mxv reclaim` does with one workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReclaimState {
    /// The run stopped the workspace's units.
    Stopped,
    /// A dry run would stop the workspace's units.
    WouldStop,
    /// The run deleted the workspace's disposable directories.
    Cleaned,
    /// A dry run would delete the workspace's disposable directories.
    WouldClean,
    /// The run finished an archive that an earlier run had stopped
    /// partway, as `mxv archive -w NAME` finishes it.
    Finished,
    /// A dry run would finish an archive that stopped partway.
    WouldFinish,
    /// The run archived the idle workspace, keeping its docker volumes.
    Archived,
    /// A dry run would archive the idle workspace.
    WouldArchive,
    /// The run left the workspace as it was, for the reason that the row
    /// gives.
    Kept,
}

/// One workspace, as `mxv reclaim` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct ReclaimRow {
    /// The workspace's name.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    pub(super) name: String,
    /// `stopped`, `would_stop`, `cleaned`, `would_clean`, `finished`,
    /// `would_finish`, `archived`, `would_archive` or `kept`.
    #[row(column)]
    pub(super) state: ReclaimState,
    /// The bytes that the run freed, or would free on a dry run, which is
    /// 0 for a workspace that it kept. For memory it is the resident
    /// memory of the workspace's processes, measured before the stop, and
    /// on Linux of its containers too.
    #[row(column)]
    pub(super) freed: Size,
    /// For memory, the resident memory of the workspace's containers,
    /// measured before the stop, and 0 for a workspace that the run kept
    /// or a disk need. On macOS Docker Desktop's virtual machine keeps the
    /// memory that stopped containers free for a while, so freed leaves it
    /// out there.
    #[row(column)]
    pub(super) containers: Size,
    /// How long ago the workspace was last active: its checkouts changed
    /// or an mxv command named it. It is null when neither happened, and
    /// for a workspace that the run kept without measuring.
    #[row(column)]
    pub(super) active: Option<Age>,
    /// Why the workspace counts as idle, for one that the run stopped or
    /// cleaned, or why the run kept it.
    #[row(column)]
    pub(super) reason: Option<String>,
}

/// The note that `mxv reclaim` prints after its rows.
pub(super) struct ReclaimSummary {
    /// What the run had to free.
    pub(super) need: Need,
    /// The workspaces that the run stopped or cleaned, or would.
    pub(super) count: usize,
    /// The bytes that the run freed, or would free.
    pub(super) freed: u64,
    /// Whether the run is a dry run.
    pub(super) planned: bool,
}

/// Prints what the run stopped or cleaned and how the bytes freed compare
/// with the need.
impl fmt::Display for ReclaimSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (verb, frees, need, what) = match (self.need, self.planned) {
            (Need::Memory(need), false) => ("stopped", "freed", need, "of resident memory"),
            (Need::Memory(need), true) => ("would stop", "would free", need, "of resident memory"),
            (Need::Disk(need), false) => ("cleaned or archived", "freed", need, "on disk"),
            (Need::Disk(need), true) => ("would clean or archive", "would free", need, "on disk"),
        };
        let workspaces = if self.count == 1 {
            "1 workspace".to_owned()
        } else {
            format!("{} workspaces", self.count)
        };
        write!(
            formatter,
            "mxv {verb} {workspaces} and {frees} {} {what}, of {} needed.",
            Size(self.freed),
            Size(need)
        )?;
        if self.freed < need {
            formatter.write_str(" No other idle workspace frees more.")?;
        }
        Ok(())
    }
}
