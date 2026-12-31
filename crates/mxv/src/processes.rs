//! The shared context of the process verbs `up`, `down`, `restart`,
//! `status`, `logs` and `ports reset`, which run a workspace's app from the
//! `mxv.toml` of its checkout, and the documents they print. The modules
//! below hold the work of the verbs.
//!
//! Each verb works on the workspace that `-w/--workspace` names, or else on
//! the one that holds the current directory. Its positional words name
//! processes.

use std::time::Duration;

use crumbkit::{Batch, Document, Listing, Stream};
use multiverse::{
    Approvals, Marker, Runs, Store, SyncMode, Volumes, Workspace, WorkspaceLock, WorkspaceName,
    in_quotes,
};

use crate::cli::StatusArgs;
use crate::endpoints::StatusRow;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::{self, Served};
use crate::rows::{LogLine, PortRow, ProcessRow, StatusSummary, UnitRow};
use crate::run_failures::{RunFailure, Start};
use crate::verbs;
pub(crate) use building::{Interrupted, finish_interruptible};
pub(crate) use down::{down, reclaim_stop};
use ending::Failed;
pub(crate) use grant_question::saved_id;
pub(crate) use lock::{lock, lock_workspace, settled};
pub(crate) use logs::logs;
pub(crate) use manifest::{refuse_creating, refuse_unfinished, required_manifest};
pub(crate) use ports_reset::ports_reset;
pub(crate) use services::{name_stopped, start_services, warn_left_out};
pub(crate) use started::task_secret_failure;
pub(crate) use status::finish_status;
pub(crate) use up::{restart, up, wait_for_person};

pub(crate) mod before_builds;
mod building;
mod down;
mod ending;
mod grant_question;
mod lock;
mod logs;
mod long_waits;
mod manifest;
mod ports_reset;
mod services;
mod started;
mod status;
#[cfg(test)]
pub(crate) mod tests;
mod up;

/// The rows and failures that `mxv up` and `mxv restart` print.
pub(crate) type Started = Batch<ProcessRow, RunFailure>;

/// What a start prints: the rows of its document, or those of its default
/// text.
pub(crate) enum StartedRows {
    /// The rows that `--json`, `--long` and `--fields` print.
    Document(Started),
    /// The rows of the default text.
    Text(Batch<UnitRow, RunFailure>),
}

/// The document of the default text of `mxv up` and `mxv restart`. mxv prints
/// it as text alone, so the JSON keeps the schemas of [`UP`] and [`RESTART`].
const STARTED_TEXT: Document<Batch<UnitRow, RunFailure>> =
    Document::new("mxv", "up", 1, "The started units, as text.");

/// The document that `mxv up` prints.
pub(crate) const UP: Document<Started> = Document::new(
    "mxv",
    "up",
    1,
    "The selected units and their dependencies, in the order they started, each running, then each unit that did not start because a unit it depends on lacks a secret, and a failure for each unit that lacks a secret.",
);

/// The document that `mxv down` prints.
pub(crate) const DOWN: Document<Batch<ProcessRow, RunFailure>> = Document::new(
    "mxv",
    "down",
    1,
    "The units that the run stopped, in the order it stopped them, and a failure for each process group that outlived SIGKILL.",
);

/// The document that `mxv restart` prints.
pub(crate) const RESTART: Document<Started> = Document::new(
    "mxv",
    "restart",
    1,
    "The restarted units and their dependencies, in the order they started, each running, then each unit that did not start because a unit it depends on lacks a secret, and a failure for each unit that lacks a secret.",
);

/// The document that `mxv status` prints.
pub(crate) const STATUS: Document<Listing<StatusRow, StatusSummary>> = Document::new(
    "mxv",
    "status",
    1,
    "Each unit of the workspace's manifest in start order, then each other unit that its run record holds, with its state, and the manifest's error when it does not parse.",
)
.when_empty(NO_UNITS);

/// The document of the default text of `mxv status`, which mxv prints as text
/// alone, so the JSON keeps the schema of [`STATUS`].
const STATUS_TEXT: Document<Listing<UnitRow, String>> =
    Document::new("mxv", "status", 1, "Each unit of the workspace, as text.").when_empty(NO_UNITS);

/// The note of a status without a unit.
const NO_UNITS: &str =
    "the workspace has no manifest that declares units, and its run record holds no unit";

/// The document that `mxv logs` prints.
pub(crate) const LOGS: Document<Stream<LogLine>> = Document::new(
    "mxv",
    "logs",
    1,
    "The last lines of a unit's log, then with --follow each line that the unit writes.",
);

/// The document that `mxv ports reset` prints.
pub(crate) const PORTS_RESET: Document<Vec<PortRow>> = Document::new(
    "mxv",
    "ports-reset",
    1,
    "Each port of the workspace's manifest and the host port that it holds after the reset.",
);

/// A workspace that a process verb works on, with the store that holds its
/// record and the run files of its processes.
pub(crate) struct Context {
    /// The store of the workspace records.
    store: Store,
    /// The run files of every workspace's processes.
    pub(crate) runs: Runs,
    /// The workspace.
    pub(crate) workspace: Workspace,
    /// The processes that the command line names after the workspace.
    processes: Vec<String>,
    /// Whether the command is `mxv restart`.
    restart: bool,
    /// Whether the builds start without asking deadband for a place, which
    /// `--now` says.
    now: bool,
    /// Whether the command prints its default text, whose rows are
    /// [`UnitRow`]s.
    text: bool,
    /// The start that failed and ended the command, or `None`.
    failed: Option<Failed>,
    /// The checks and `sign_in`s that a person approved for the workspace.
    approvals: Approvals,
}

impl Context {
    /// Returns the command that a person runs again to grant what its units
    /// ask for.
    fn starting(&self) -> Start<'_> {
        Start {
            units: &self.processes,
            restart: self.restart,
            now: self.now,
        }
    }

    /// Narrows the mark that `mxv reclaim` left on the workspace once
    /// `up`, `restart` or `down` has started or stopped the processes
    /// `names`, or every process when `names` is empty, while the command
    /// holds the workspace's lock. The mark keeps the processes that are
    /// still to start.
    fn forget_reclaim(&mut self, names: &[String]) -> Result<(), MxvFailure> {
        let Some(mark) = &self.workspace.reclaimed else {
            return Ok(());
        };
        let left = mark.without(names);
        if left.as_ref() != Some(mark) {
            self.workspace.reclaimed = left;
            self.store.update(&mut self.workspace)?;
        }
        Ok(())
    }

    /// Writes the marker `.deadband-workspace` in the workspace's directory
    /// when it is missing, so a job that a person runs by hand in the
    /// workspace shows its name in `deadband status`. `up`, `restart`,
    /// `run` and `exec` call it while they hold the workspace's lock
    /// (`lock`), so a workspace made before mxv wrote markers gains one.
    /// A marker that cannot be written, or an entry of its name that is not
    /// a file, gives a warning and the verb carries on, because mxv's own
    /// jobs name their workspace to deadband without the marker.
    ///
    /// # Errors
    ///
    /// Returns the failure for [`multiverse::Error::WrongLock`] when
    /// `lock` is not the lock of the workspace.
    pub(crate) fn mark(&self, lock: &WorkspaceLock) -> Result<(), MxvFailure> {
        lock.check(&self.workspace.name)?;
        let warning = match multiverse::ensure_marker(&self.workspace.path) {
            Ok(Marker::Written | Marker::Present) => return Ok(()),
            Ok(Marker::Blocked(path)) => format!(
                "{} is not a file, so deadband cannot show the workspace of a job run by hand in it",
                in_quotes(&path.display())
            ),
            Err(error) => format!(
                "mxv {error}, so deadband cannot show the workspace of a job run by hand in it"
            ),
        };
        crate::warn(&[warning]);
        Ok(())
    }
}

/// Returns the context of the workspace that `-w` names, or else of the
/// one that holds the current directory, and the processes `processes`.
pub(crate) fn context(
    environment: &Environment,
    workspace: Option<&String>,
    processes: &[String],
) -> Result<Context, crumbkit::Error> {
    let store = Store::new(environment.records()?);
    let runs = environment
        .runs()?
        .with_port_range(environment.port_range()?);
    let workspace = match workspace {
        Some(text) => {
            let name = verbs::parse_name(text)?;
            store
                .read(&name)
                .map_err(MxvFailure::from)?
                .ok_or_else(|| MxvFailure::NotFound { name: text.clone() })?
        }
        None => current(&store, environment)?.ok_or(RunFailure::NotCurrent)?,
    };
    touch(&runs, &workspace.name);
    Ok(Context {
        store,
        runs,
        approvals: crate::preflight::approvals(environment, &workspace),
        workspace,
        processes: processes.to_vec(),
        restart: false,
        now: false,
        text: false,
        failed: None,
    })
}

/// How often `mxv exec` and `mxv logs --follow` touch the workspace again
/// while they run, well inside the shortest idle age that `mxv reclaim`
/// accepts.
pub(crate) const TOUCH_EVERY: Duration = Duration::from_secs(5 * 60);

/// Records that an mxv command named the workspace `name` now, which
/// `mxv reclaim` reads as activity. A touch that cannot be written changes
/// nothing the command does, so its failure is ignored, and the workspace
/// then reads as last named earlier.
fn touch(runs: &Runs, name: &WorkspaceName) {
    let _ = runs.touch(name);
}

/// Records that an mxv command named the workspace `name` now, as
/// [`touch`] does, for the verbs that read a workspace without a process
/// context, such as `show` and `cd`.
pub(crate) fn touch_named(environment: &Environment, name: &WorkspaceName) {
    if let Ok(runs) = environment.runs() {
        touch(&runs, name);
    }
}

/// Returns the workspace whose directory holds the current directory, or `None`.
pub(crate) fn current(
    store: &Store,
    environment: &Environment,
) -> Result<Option<Workspace>, MxvFailure> {
    let Some(dir) = environment.current_dir() else {
        return Ok(None);
    };
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    Ok(store.list()?.workspaces.into_iter().find(|workspace| {
        let path = workspace
            .path
            .canonicalize()
            .unwrap_or_else(|_| workspace.path.clone());
        dir.starts_with(path)
    }))
}

/// Brings the proxy in line with the workspace's routes while the command
/// still holds the workspace's lock, and leaves what it says in `served`.
fn sync_proxy(environment: &Environment, context: &Context, mode: SyncMode, served: &mut Served) {
    proxy::sync(
        environment,
        &context.store,
        &context.workspace,
        mode,
        served,
    );
}

/// Returns the names of the running processes of `workspace`, for the
/// refusal of `mxv remove`.
pub(crate) fn running(
    environment: &Environment,
    workspace: &Workspace,
) -> Result<Vec<String>, MxvFailure> {
    Ok(environment.runs()?.running(workspace)?)
}

/// Returns one warning for each reason in `held` that phase kept the run
/// record of the workspace `name`.
pub(crate) fn held_sentences(name: &WorkspaceName, held: Vec<String>) -> Vec<String> {
    held.into_iter()
        .map(|reason| {
            format!("the run record of {name} stays, because {reason}; stop that process yourself")
        })
        .collect()
}

/// Returns the docker volumes of `workspace`, for the refusal of `mxv
/// remove`.
pub(crate) fn volumes(
    environment: &Environment,
    workspace: &Workspace,
) -> Result<Volumes, MxvFailure> {
    Ok(environment.runs()?.volumes(workspace)?)
}

/// Returns the docker containers of `workspace`, running or stopped, which
/// `mxv remove` removes.
pub(crate) fn containers(
    environment: &Environment,
    workspace: &Workspace,
) -> Result<Vec<String>, MxvFailure> {
    Ok(environment.runs()?.docker_containers(workspace)?)
}

/// Pins or unpins, as `pinned` says, the workspace that `workspace` names,
/// or else the one that holds the current directory, while it holds the
/// workspace's lock, and returns its record.
pub(crate) fn set_pinned(
    environment: &Environment,
    workspace: Option<&String>,
    pinned: bool,
) -> Result<Workspace, crumbkit::Error> {
    let mut context = context(environment, workspace, &[])?;
    let _lock = context.lock_live()?;
    if context.workspace.pinned != pinned {
        context.workspace.pinned = pinned;
        context
            .store
            .update(&mut context.workspace)
            .map_err(MxvFailure::from)?;
    }
    Ok(context.workspace)
}
