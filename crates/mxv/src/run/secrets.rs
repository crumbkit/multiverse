//! The secrets of a declared task: the question that a person answers before
//! `mxv run` takes the workspace's lock, and the read under the lock, before
//! any service starts.

use crumbkit::Run;
use multiverse::{Outside, TaskSecrets, printable};

use super::Ready;
use crate::failures::MxvFailure;
use crate::grants::{Waits, question};
use crate::processes::before_builds::tell;
use crate::processes::{self, Context};
use crate::run_failures::{TaskCall, Unfinished};

/// Asks the person at the terminal to let mxv read each secret of `task` that
/// no person approved for it, and records a yes. Without a terminal, with
/// `--no-input` or when a coding agent runs mxv it asks nothing. After a no, and
/// when mxv cannot compare the secrets, it does nothing either, because
/// [`Ready::read_secrets`] compares under the lock and refuses the task there.
///
/// # Errors
///
/// Returns the failures of saving the workspace's stable id, and [`Unfinished`]
/// when the approval cannot be written.
pub(super) fn ask_first(
    output: &mut Run,
    context: &Context,
    task: &TaskSecrets,
) -> Result<(), crumbkit::Error> {
    if output.no_input() || !crate::person_can_answer() {
        return Ok(());
    }
    let (runs, workspace) = (&context.runs, &context.workspace);
    let Ok(manifest) = workspace.manifest() else {
        return Ok(());
    };
    let id = processes::saved_id(context)?;
    let tasks = std::slice::from_ref(task);
    let asks = runs.task_secret_granting(&id, workspace, &manifest.unwrap_or_default(), tasks);
    let asks = asks.ok().and_then(Result::ok).unwrap_or_default();
    let Some(waits) = Waits::new(workspace, &id, Outside::default(), None, asks) else {
        return Ok(());
    };
    if crate::ask(output, &question(crate::screen(), &waits)) {
        waits.grant(runs).map_err(|unwritten| Unfinished {
            error: MxvFailure::from(unwritten.error),
            granted: Vec::new(),
            left: vec![waits.repository().to_owned()],
            first: *unwritten.first,
        })?;
    }
    Ok(())
}

impl Ready<'_> {
    /// Compares the secrets of `task` with the approvals under the workspace's
    /// lock and reads their values, before any service starts, and warns of each
    /// optional one that stays unset. `call` is the task as the caller named it.
    ///
    /// # Errors
    ///
    /// Returns the failure of a required secret that no person approved for the
    /// task or that cannot be read. The task must then not run.
    pub(super) fn read_secrets(
        &mut self,
        context: &Context,
        task: &TaskSecrets,
        call: TaskCall,
    ) -> Result<(), crumbkit::Error> {
        let read = context
            .runs
            .read_task_secrets(
                &self.lock,
                &context.workspace,
                &self.manifest,
                &mut self.prepared,
                &mut |told| tell(told, false, false),
            )
            .map_err(MxvFailure::from)?;
        let notes = match read {
            Ok(notes) => notes,
            Err(failure) => {
                return Err(processes::task_secret_failure(context, *failure, call).into());
            }
        };
        let warnings: Vec<String> = notes
            .iter()
            .map(|note| format!("{}: {}", task.consumer(), printable(note.message())))
            .collect();
        crate::warn(&warnings);
        Ok(())
    }
}
