//! Takes a workspace's lock, and reads the workspace's record again under
//! it.

use std::time::Duration;

use multiverse::{Error, Runs, Store, Workspace, WorkspaceLock, WorkspaceName};

use super::Context;
use super::manifest::{refuse_creating, refuse_unfinished};
use crate::environment::Environment;
use crate::failures::MxvFailure;

impl Context {
    /// Takes the workspace's lock, which `up`, `down` and `restart` hold
    /// while they start or stop its processes, then reads the workspace's
    /// record again, so the ports are the ones that a command which held
    /// the lock before stored. A record that held no stable id before the
    /// wait and holds one after counts as the same workspace, because any
    /// write gives such a record its first id; so a workspace without an
    /// id that another workspace of the name replaced during the wait is
    /// not detected. A record that held an id and holds none after the
    /// wait, which only an older mxv writes, also counts as the same.
    ///
    /// # Errors
    ///
    /// Returns [`MxvFailure::NotFound`] when the record is gone once the
    /// command holds the lock, such as when an `mxv archive` held the lock
    /// first and deleted it, and [`MxvFailure::Replaced`] when the record
    /// under the lock holds another stable id than the one the command
    /// read before, because an `mxv restore` or `mxv new` made another
    /// workspace of the name meanwhile. The command then writes nothing
    /// and starts or stops nothing.
    pub(crate) fn lock(&mut self) -> Result<WorkspaceLock, MxvFailure> {
        let lock = self.runs.lock(&self.workspace.name)?;
        self.workspace = same_workspace(&self.workspace, self.store.read(&self.workspace.name)?)?;
        Ok(lock)
    }

    /// Takes the workspace's lock as [`Context::lock`] does, for a command
    /// that starts, runs or changes the workspace's units or pins it, and
    /// refuses a workspace that `mxv new` did not finish, whose checkouts
    /// may be missing or partial.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Context::lock`], and
    /// [`MxvFailure::Creating`] when the record that it read under the lock
    /// is in the state `creating`.
    pub(crate) fn lock_live(&mut self) -> Result<WorkspaceLock, MxvFailure> {
        let lock = self.lock()?;
        refuse_creating(&self.workspace)?;
        Ok(lock)
    }

    /// Refuses a workspace that `mxv new` or `mxv add` did not finish, as
    /// [`settled`] does, for `mxv run` and `mxv exec` before they read the
    /// workspace's tasks.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`settled`] and of [`refuse_unfinished`].
    pub(crate) fn refuse_unfinished(&mut self) -> Result<(), MxvFailure> {
        self.workspace = settled(
            || Ok(self.runs.clone()),
            &self.store,
            &self.workspace,
            |workspace| refuse_unfinished(workspace, self.runs.mirrors()),
        )?;
        Ok(())
    }

    /// Takes the workspace's lock as [`Context::lock_live`] does, for a task
    /// of `mxv run` or a command of `mxv exec` with no unit. When another
    /// command still holds the lock after the usual wait, such as an
    /// `mxv run` that starts the services, it says so in one line on
    /// standard error and waits up to [`TASK_LOCK_WAIT`] more. mxv has
    /// started nothing yet, so a Ctrl-C during the wait ends it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Context::lock_live`].
    pub(crate) fn lock_live_waiting(&mut self) -> Result<WorkspaceLock, MxvFailure> {
        match self.lock_live() {
            Err(MxvFailure::Library(Error::Busy { .. })) => {}
            taken => return taken,
        }
        crate::notice(&format!(
            "waiting for another mxv command of the workspace {} to finish",
            self.workspace.name
        ));
        // Only this lock waits longer, so the command's own runs keep the
        // usual wait for every other lock.
        let usual = self.runs.clone();
        self.runs = usual.clone().with_lock_wait(TASK_LOCK_WAIT);
        let taken = self.lock_live();
        self.runs = usual;
        taken
    }
}

/// How long a task of `mxv run` waits for the workspace's lock once it has
/// said that it waits, which is how long it waits for phase's lock.
const TASK_LOCK_WAIT: Duration = Duration::from_secs(600);

/// Returns `read`, the record of the workspace `before` that a command
/// read again once it held the workspace's lock, when it is the same
/// workspace as `before`. A record that holds no stable id before or after
/// the wait counts as the same workspace, as [`Context::lock`] says.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when `read` is `None`, and
/// [`MxvFailure::Replaced`] when `read` holds another stable id than
/// `before`.
fn same_workspace(before: &Workspace, read: Option<Workspace>) -> Result<Workspace, MxvFailure> {
    let read = read.ok_or_else(|| MxvFailure::NotFound {
        name: before.name.to_string(),
    })?;
    if let (Some(was), Some(now)) = (&before.id, &read.id)
        && was != now
    {
        return Err(MxvFailure::Replaced {
            name: before.name.to_string(),
            id: now.to_string(),
        });
    }
    Ok(read)
}

/// Returns the record of `workspace` that `refuse` accepts, for a command
/// that `refuse` stops at a workspace or a checkout that is not finished.
/// `mxv new` and `mxv add` hold the workspace's lock until they finish, so
/// when `refuse` fails, this tries the lock once, without a wait. While
/// another command holds it, the failure says so. Otherwise it reads the
/// record again, because the other command may have finished since the first
/// read. For a workspace that `refuse` accepts at once, it takes no lock and
/// does not call `runs`, which returns the run files that hold the lock.
///
/// # Errors
///
/// Returns [`Error::Busy`] while another command holds the lock, the errors
/// of [`Context::lock`] for the second read, and the failure of `refuse`
/// when no command holds the lock or mxv cannot try it.
pub(crate) fn settled(
    runs: impl FnOnce() -> Result<Runs, MxvFailure>,
    store: &Store,
    workspace: &Workspace,
    refuse: impl Fn(&Workspace) -> Result<(), MxvFailure>,
) -> Result<Workspace, MxvFailure> {
    let Err(refusal) = refuse(workspace) else {
        return Ok(workspace.clone());
    };
    let once = |runs: Runs| Ok(runs.with_lock_wait(Duration::ZERO).lock(&workspace.name)?);
    let lock = match runs().and_then(once) {
        Ok(lock) => lock,
        Err(busy @ MxvFailure::Library(Error::Busy { .. })) => return Err(busy),
        Err(_) => return Err(refusal),
    };
    let read = same_workspace(workspace, store.read(&workspace.name)?)?;
    drop(lock);
    refuse(&read)?;
    Ok(read)
}

/// Takes the lock of `workspace`, which `up` and `down` also take, and
/// reads its record again under the lock, for `mxv add`. It returns the
/// lock and the record under it.
///
/// # Errors
///
/// Returns the errors of [`Context::lock`]: [`MxvFailure::NotFound`] when
/// the record is gone once the command holds the lock, and
/// [`MxvFailure::Replaced`] when another workspace of the name, with
/// another stable id, took the name while the command waited.
pub(crate) fn lock_workspace(
    environment: &Environment,
    workspace: &Workspace,
) -> Result<(WorkspaceLock, Workspace), MxvFailure> {
    let lock = environment.runs()?.lock(&workspace.name)?;
    let read = same_workspace(
        workspace,
        Store::new(environment.records()?).read(&workspace.name)?,
    )?;
    Ok((lock, read))
}

/// Takes the lock of the workspace `name`, which `up` and `down` also
/// take, so `mxv clean` deletes nothing while they start or stop it.
pub(crate) fn lock(
    environment: &Environment,
    name: &WorkspaceName,
) -> Result<WorkspaceLock, MxvFailure> {
    Ok(environment.runs()?.lock(name)?)
}
